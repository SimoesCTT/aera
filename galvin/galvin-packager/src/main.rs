use std::env;
use std::fs;
use std::process;

use galvin_format::ed25519::public_key_from_seed;
use galvin_format::{serialize_signed_into, CapabilityMask, GVN_HEADER_SIZE};

fn parse_capabilities(spec: &str) -> Result<CapabilityMask, String> {
    let mut mask = 0u64;
    if spec.trim().is_empty() || spec == "none" {
        return Ok(CapabilityMask::NONE);
    }
    for token in spec.split(',') {
        match token.trim() {
            "read" => mask |= CapabilityMask::READ.0,
            "write" => mask |= CapabilityMask::WRITE.0,
            "execute" => mask |= CapabilityMask::EXECUTE.0,
            "grant" => mask |= CapabilityMask::GRANT.0,
            "device_io" => mask |= CapabilityMask::DEVICE_IO.0,
            "graphics_submit" => mask |= CapabilityMask::GRAPHICS_SUBMIT.0,
            "ipc_send" => mask |= CapabilityMask::IPC_SEND.0,
            "ipc_recv" => mask |= CapabilityMask::IPC_RECV.0,
            "thelevel_alloc" => mask |= CapabilityMask::THELEVEL_ALLOC.0,
            "spawn_child" => mask |= CapabilityMask::SPAWN_CHILD.0,
            other => return Err(format!("Unknown capability right: '{other}'")),
        }
    }
    Ok(CapabilityMask(mask))
}

fn parse_hex_32(hex: &str) -> Result<[u8; 32], String> {
    let clean = hex.trim();
    if clean.len() != 64 {
        return Err(format!("Expected 64 hex chars (32 bytes), got {}", clean.len()));
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16)
            .map_err(|e| format!("Invalid hex at byte {i}: {e}"))?;
    }
    Ok(out)
}

fn load_seed_from_file(path: &str) -> Result<[u8; 32], String> {
    let raw = fs::read(path).map_err(|e| format!("Failed to read key '{path}': {e}"))?;
    if raw.len() == 32 {
        let mut out = [0u8; 32];
        out.copy_from_slice(&raw);
        return Ok(out);
    }
    let text = core::str::from_utf8(&raw).map_err(|_| "Key file is neither 32 raw bytes nor 64-char hex".to_string())?;
    parse_hex_32(text)
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn print_usage() {
    eprintln!("galvin-packager 0.2.0 — AERA Sovereign .gvn Package Builder & Ed25519 Signer");
    eprintln!("Usage:");
    eprintln!("  galvin-packager pack <name> <input.elf> <output.gvn> [--caps read,execute,graphics_submit] [--key <seed.key>]");
    eprintln!("  galvin-packager pubkey <seed.key>");
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_usage();
        process::exit(1);
    }

    match args[1].as_str() {
        "pubkey" => {
            if args.len() != 3 {
                print_usage();
                process::exit(1);
            }
            let seed = match load_seed_from_file(&args[2]) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("[GVN-KEY] {e}");
                    process::exit(1);
                }
            };
            let pk = public_key_from_seed(&seed);
            println!("{}", encode_hex(&pk));
        }
        "pack" => {
            if args.len() < 5 {
                print_usage();
                process::exit(1);
            }
            let pkg_name = &args[2];
            let elf_path = &args[3];
            let out_path = &args[4];

            let mut caps_str = String::new();
            let mut key_path: Option<String> = None;

            let mut i = 5;
            while i < args.len() {
                match args[i].as_str() {
                    "--caps" if i + 1 < args.len() => {
                        caps_str = args[i + 1].clone();
                        i += 2;
                    }
                    "--key" if i + 1 < args.len() => {
                        key_path = Some(args[i + 1].clone());
                        i += 2;
                    }
                    other => {
                        eprintln!("Unrecognized argument: {other}");
                        print_usage();
                        process::exit(1);
                    }
                }
            }

            let caps = match parse_capabilities(&caps_str) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("[GVN-PACK] Error: {e}");
                    process::exit(1);
                }
            };

            let seed = match key_path {
                Some(ref kp) => match load_seed_from_file(kp) {
                    Ok(s) => Some(s),
                    Err(e) => {
                        eprintln!("[GVN-PACK] Key error: {e}");
                        process::exit(1);
                    }
                },
                None => None,
            };

            let elf_bytes = match fs::read(elf_path) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("[GVN-PACK] Failed to read ELF '{elf_path}': {e}");
                    process::exit(1);
                }
            };

            if elf_bytes.len() < 4 || &elf_bytes[0..4] != b"\x7fELF" {
                eprintln!("[GVN-PACK] Rejected '{elf_path}': missing 0x7F 'ELF' header");
                process::exit(1);
            }

            let mut out_buf = vec![0u8; GVN_HEADER_SIZE + elf_bytes.len()];
            let written = match serialize_signed_into(
                &mut out_buf,
                pkg_name,
                caps,
                0,
                &elf_bytes,
                seed.as_ref(),
            ) {
                Ok(n) => n,
                Err(e) => {
                    eprintln!("[GVN-PACK] Serialization failed: {e:?}");
                    process::exit(1);
                }
            };

            if let Err(e) = fs::write(out_path, &out_buf[..written]) {
                eprintln!("[GVN-PACK] Failed to write '{out_path}': {e}");
                process::exit(1);
            }

            let signed_status = if seed.is_some() { "ED25519-SIGNED" } else { "UNSIGNED" };
            println!(
                "[GVN-PACK] Built '{out_path}' ({written} bytes) | name='{pkg_name}' caps=0x{:016x} aera_rights=0x{:08x} [{signed_status}]",
                caps.0,
                caps.aera_cap_rights_bits()
            );
        }
        _ => {
            print_usage();
            process::exit(1);
        }
    }
}
