use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=assets/vektor.ico");
    println!("cargo:rerun-if-changed=VektorLogo.png");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_path = manifest_dir.join("assets").join("vektor.ico");
    let ico_bytes = match fs::read(&ico_path) {
        Ok(b) => b,
        Err(e) => panic!("Failed to read {}: {e}", ico_path.display()),
    };

    let res_bytes = build_win32_icon_res(&ico_bytes)
        .expect("Failed to convert assets/vektor.ico into Win32 .res resource");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("vektor_icon.res");
    fs::write(&res_path, res_bytes).expect("Failed to write vektor_icon.res");

    println!("cargo:rustc-link-arg-bin=vektor={}", res_path.display());
}

fn read_u16_le(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32_le(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn push_res_record(out: &mut Vec<u8>, type_id: u16, name_id: u16, data: &[u8], mem_flags: u16, lang: u16) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize (32 for two ordinal IDs)
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&mem_flags.to_le_bytes()); // MemoryFlags
    out.extend_from_slice(&lang.to_le_bytes()); // LanguageId
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn build_win32_icon_res(ico: &[u8]) -> Option<Vec<u8>> {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    const MEM_FLAGS_ICON: u16 = 0x1010;
    const MEM_FLAGS_GROUP: u16 = 0x1030;
    const LANG_NEUTRAL: u16 = 0x0409;

    if read_u16_le(ico, 0)? != 0 || read_u16_le(ico, 2)? != 1 {
        return None;
    }
    let count = read_u16_le(ico, 4)? as usize;
    if count == 0 || ico.len() < 6 + count * 16 {
        return None;
    }

    let mut out = Vec::with_capacity(ico.len() + 512);
    // Mandatory 32-byte Win32 .res file signature header.
    push_res_record(&mut out, 0, 0, &[], 0, 0);

    let mut group_payload = Vec::with_capacity(6 + count * 14);
    group_payload.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    group_payload.extend_from_slice(&1u16.to_le_bytes()); // idType = 1 (icon)
    group_payload.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let dir_off = 6 + i * 16;
        let width = ico[dir_off];
        let height = ico[dir_off + 1];
        let color_count = ico[dir_off + 2];
        let reserved = ico[dir_off + 3];
        let planes = read_u16_le(ico, dir_off + 4)?.max(1);
        let bit_count = read_u16_le(ico, dir_off + 6)?.max(32);
        let bytes_in_res = read_u32_le(ico, dir_off + 8)? as usize;
        let img_offset = read_u32_le(ico, dir_off + 12)? as usize;
        let img_end = img_offset.checked_add(bytes_in_res)?;
        let img_slice = ico.get(img_offset..img_end)?;

        let icon_id = (i + 1) as u16;
        push_res_record(&mut out, RT_ICON, icon_id, img_slice, MEM_FLAGS_ICON, LANG_NEUTRAL);

        // GRPICONDIRENTRY (14 bytes)
        group_payload.push(width);
        group_payload.push(height);
        group_payload.push(color_count);
        group_payload.push(reserved);
        group_payload.extend_from_slice(&planes.to_le_bytes());
        group_payload.extend_from_slice(&bit_count.to_le_bytes());
        group_payload.extend_from_slice(&(bytes_in_res as u32).to_le_bytes());
        group_payload.extend_from_slice(&icon_id.to_le_bytes());
    }

    push_res_record(
        &mut out,
        RT_GROUP_ICON,
        1,
        &group_payload,
        MEM_FLAGS_GROUP,
        LANG_NEUTRAL,
    );
    Some(out)
}
