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

/// A ring three quarters full, `n` by `n`, as an icon keeps it: BGRA from the bottom up, and an empty mask.
fn ring(n: usize) -> Vec<u8> {
    let mut b = Vec::new();
    for v in [40u32, n as u32, 2 * n as u32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        b.extend(v.to_le_bytes());
    }
    let (mid, k) = ((n as f32 - 1.0) / 2.0, n as f32 / 64.0);
    for y in (0..n).rev() {
        for x in 0..n {
            let (x, y) = (x as f32 - mid, y as f32 - mid);
            let r = x.hypot(y);
            let edge = ((r - 14.0 * k).min(31.0 * k - r) + 0.5).clamp(0.0, 1.0);
            let c: [u8; 3] = if x < 0.0 && y < 0.0 { [0x78, 0x84, 0x8a] } else { [0x3c, 0xa6, 0xf0] };
            b.extend(c);
            b.push((edge * 255.0) as u8);
        }
    }
    b.resize(b.len() + n * n.div_ceil(32) * 4, 0);
    b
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
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let mut out = Vec::new();
    resource(&mut out, 0, 0, &[]);
    out[8..16].copy_from_slice(&[0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0]);
    out[20..22].fill(0);
    let sizes = [16usize, 20, 24, 32, 48, 64];
    let mut group = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    for (i, n) in sizes.iter().enumerate() {
        let picture = ring(*n);
        group.extend([*n as u8, *n as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((picture.len() as u32).to_le_bytes());
        group.extend((i as u16 + 1).to_le_bytes());
        resource(&mut out, 3, i as u16 + 1, &picture);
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
