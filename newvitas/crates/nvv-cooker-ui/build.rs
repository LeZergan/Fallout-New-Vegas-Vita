// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! The program's picture and what Windows says of it, as a resource file for the linker.

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// A resource: its kind and number, language neutral.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for n in [0xFFFF, kind, 0xFFFF, id] {
        out.extend(n.to_le_bytes());
    }
    out.extend([0; 4]); // data version
    out.extend(0x1030u16.to_le_bytes());
    out.extend([0; 2 + 4 + 4]); // language, version, characteristics
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// A block of the version resource: its key, value and what is in it.
fn block(key: &str, value: &[u8], text: bool, inside: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0; 6];
    b.extend(wide(key));
    b.resize(b.len().next_multiple_of(4), 0);
    b.extend(value);
    for i in inside {
        b.resize(b.len().next_multiple_of(4), 0);
        b.extend(i);
    }
    let len = b.len() as u16;
    b[..2].copy_from_slice(&len.to_le_bytes());
    b[2..4].copy_from_slice(&((if text { value.len() / 2 } else { value.len() }) as u16).to_le_bytes());
    b[4..6].copy_from_slice(&u16::from(text).to_le_bytes());
    b
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=cooker.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let mut out = Vec::new();
    resource(&mut out, 0, 0, &[]);
    out[8..16].copy_from_slice(&[0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0]);
    out[20..22].fill(0);
    // The .ico file taken apart: its list, and each picture as a resource of its own.
    let ico = std::fs::read("cooker.ico").unwrap();
    let n = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut group = ico[..6].to_vec();
    for i in 0..n {
        let of = &ico[6 + 16 * i..][..16];
        let num = |a: usize| u32::from_le_bytes(of[a..a + 4].try_into().unwrap()) as usize;
        group.extend(&of[..12]);
        group.extend((i as u16 + 1).to_le_bytes());
        resource(&mut out, 3, i as u16 + 1, &ico[num(12)..][..num(8)]);
    }
    resource(&mut out, 14, 1, &group);
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let n: Vec<u32> = version.split('.').map(|v| v.parse().unwrap_or(0)).collect();
    let (high, low) = (n[0] << 16 | n[1], n[2] << 16);
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x1_0000, high, low, high, low, 0x3F, 0, 0x4_0004, 1, 0, 0, 0u32].iter().flat_map(|v| v.to_le_bytes()).collect();
    let name = "Fallout: New Vegas Cooker";
    let texts = [("FileDescription", name), ("ProductName", name), ("FileVersion", &version), ("ProductVersion", &version), ("LegalCopyright", "GNU GPL version 3 or later")];
    let texts: Vec<Vec<u8>> = texts.iter().map(|(k, v)| block(k, &wide(v), true, &[])).collect();
    let info = block("VS_VERSION_INFO", &fixed, false, &[
        block("StringFileInfo", &[], true, &[block("040904B0", &[], true, &texts)]),
        block("VarFileInfo", &[], true, &[block("Translation", &[9, 4, 0xB0, 4], false, &[])]),
    ]);
    resource(&mut out, 16, 1, &info);
    let at = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("cooker.res");
    std::fs::write(&at, out).unwrap();
    println!("cargo:rustc-link-arg-bins={}", at.display());
}
