#![no_std]
#![cfg_attr(not(feature = "aera-ring3"), forbid(unsafe_code))]

//! **Galvin Installer Engine (`galvin-installer`) — M3 Complete**
//!
//! Operates in AERA Ring-3 user space as a zero-allocation capability loader.
//! Validates `.gvn` structure, SHA-256 payload integrity, and RFC 8032 Ed25519
//! cryptographic signature against a pinned 32-byte root public key before
//! invoking AERA's `int 0x80` syscall gate (`Syscall::GvnVerifySpawn = 14`).

use galvin_format::{CapabilityMask, GvnError, GvnPackage};

/// Syscall number extending AERA `abi::Syscall` immediately after `SleepTicks = 13`.
pub const SYS_GVN_VERIFY_SPAWN: u64 = 14;

/// C-layout descriptor passed via RDI to AERA's kernel capability loader (`int 0x80`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelLoadRequest {
    pub elf_ptr: usize,
    pub elf_len: usize,
    pub requested_caps: u64,
    pub aera_cap_rights: u32,
    pub flags: u16,
    pub reserved: u16,
    pub digest: [u8; 32],
    pub signature: [u8; 64],
}

/// Trait abstracting AERA's Ring-3 `int 0x80` syscall boundary.
pub trait AeraKernelBridge {
    /// Submit a cryptographically verified `.gvn` payload to AERA for ELF64 loading,
    /// capability grant (`capability::grant(pid, CapRights)`), and scheduler enqueue.
    fn kernel_verify_and_spawn(&mut self, req: &KernelLoadRequest) -> Result<u64, i64>;
}

/// Live x86_64 Ring-3 syscall bridge invoking AERA's `int 0x80` gate (`RAX = 14`, `RDI = &req`).
#[cfg(feature = "aera-ring3")]
pub struct LiveAeraRing3Bridge;

#[cfg(feature = "aera-ring3")]
impl AeraKernelBridge for LiveAeraRing3Bridge {
    #[inline]
    fn kernel_verify_and_spawn(&mut self, req: &KernelLoadRequest) -> Result<u64, i64> {
        let result: u64;
        unsafe {
            core::arch::asm!(
                "int 0x80",
                inlateout("rax") SYS_GVN_VERIFY_SPAWN => result,
                in("rdi") req as *const KernelLoadRequest as u64,
                lateout("rcx") _,
                lateout("r11") _,
            );
        }
        let signed = result as i64;
        if signed < 0 {
            Err(signed)
        } else {
            Ok(result)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallError {
    Format(GvnError),
    CapabilityPolicyDenied,
    KernelRejected(i64),
}

impl From<GvnError> for InstallError {
    fn from(e: GvnError) -> Self {
        Self::Format(e)
    }
}

/// Zero-allocation package staging and Ed25519 trust verification engine.
pub struct GalvinInstaller {
    trusted_root_pubkey: [u8; 32],
    allowed_cap_ceiling: CapabilityMask,
}

impl GalvinInstaller {
    pub const fn new(trusted_root_pubkey: [u8; 32], allowed_cap_ceiling: CapabilityMask) -> Self {
        Self {
            trusted_root_pubkey,
            allowed_cap_ceiling,
        }
    }

    /// Stage, verify Ed25519 signature + SHA-256 digest, enforce local capability ceiling,
    /// and delegate process instantiation to the AERA microkernel.
    pub fn install<B: AeraKernelBridge>(
        &self,
        raw_gvn: &[u8],
        bridge: &mut B,
    ) -> Result<u64, InstallError> {
        let pkg = GvnPackage::parse(raw_gvn)?;

        // Reject undefined capability bits even if a permissive ceiling
        // would otherwise contain them.
        if !pkg.header.capabilities.has_only_known_bits() {
            return Err(InstallError::CapabilityPolicyDenied);
        }

        // Enforce local capability ceiling before cryptographic or syscall work
        if !self.allowed_cap_ceiling.contains(pkg.header.capabilities) {
            return Err(InstallError::CapabilityPolicyDenied);
        }

        // Verify SHA-256 payload digest and Ed25519 detached signature
        pkg.verify_cryptographic_trust(&self.trusted_root_pubkey)?;

        let req = KernelLoadRequest {
            elf_ptr: pkg.payload.as_ptr() as usize,
            elf_len: pkg.payload.len(),
            requested_caps: pkg.header.capabilities.0,
            aera_cap_rights: pkg.header.capabilities.aera_cap_rights_bits(),
            flags: pkg.header.flags,
            reserved: 0,
            digest: *pkg.header.digest,
            signature: *pkg.header.signature,
        };

        bridge
            .kernel_verify_and_spawn(&req)
            .map_err(InstallError::KernelRejected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use galvin_format::ed25519::public_key_from_seed;
    use galvin_format::serialize_signed_into;

    struct MockAeraKernel {
        last_rights: u32,
        next_pid: u64,
    }

    impl AeraKernelBridge for MockAeraKernel {
        fn kernel_verify_and_spawn(&mut self, req: &KernelLoadRequest) -> Result<u64, i64> {
            self.last_rights = req.aera_cap_rights;
            let pid = self.next_pid;
            self.next_pid += 1;
            Ok(pid)
        }
    }

    #[test]
    fn verifies_ed25519_and_enforces_aera_cap_rights() {
        let seed = [0x77u8; 32];
        let root_pk = public_key_from_seed(&seed);
        let wrong_pk = public_key_from_seed(&[0x99u8; 32]);

        let elf = b"\x7fELF_AERA_RING3_SERVICE";
        let mut buf = [0u8; 512];

        let caps = CapabilityMask(
            CapabilityMask::READ.0
                | CapabilityMask::EXECUTE.0
                | CapabilityMask::GRAPHICS_SUBMIT.0
                | CapabilityMask::THELEVEL_ALLOC.0,
        );
        let len = serialize_signed_into(&mut buf, "copper-ui", caps, 0, elf, Some(&seed)).unwrap();

        let mut kernel = MockAeraKernel {
            last_rights: 0,
            next_pid: 15,
        };

        // Valid root key + sufficient ceiling succeeds
        let installer = GalvinInstaller::new(root_pk, CapabilityMask(0xFFFF));
        let pid = installer.install(&buf[..len], &mut kernel).unwrap();
        assert_eq!(pid, 15);
        assert_eq!(kernel.last_rights, (1 << 0) | (1 << 2) | (1 << 5));

        // Untrusted key is rejected before syscall boundary
        let untrusted = GalvinInstaller::new(wrong_pk, CapabilityMask(0xFFFF));
        assert_eq!(
            untrusted.install(&buf[..len], &mut kernel),
            Err(InstallError::Format(GvnError::InvalidSignature))
        );

        // Capability escalation beyond ceiling is denied
        let restricted = GalvinInstaller::new(root_pk, CapabilityMask::READ);
        assert_eq!(
            restricted.install(&buf[..len], &mut kernel),
            Err(InstallError::CapabilityPolicyDenied)
        );
    }
}
