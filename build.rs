//! Builds the ish icon (assets/logo/ish.ico) into ish.exe, so Explorer, the taskbar and
//! shortcuts show it. Does nothing for other systems.
//!
//! The icon goes in as a Win32 resource. The .res file is written here because its format is
//! small and the MSVC linker reads it directly; the GNU toolchain needs windres, which comes
//! with MinGW, to turn it into an object file.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

const ICON: &str = "assets/logo/ish.ico";
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let ico = fs::read(ICON).unwrap_or_else(|e| panic!("{ICON}: {e}"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let res = out.join("ish.res");
    fs::write(&res, icon_resource(&ico)).expect("write ish.res");

    let linkable = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        Some(res)
    } else {
        res_to_object(&res, &out.join("ish-res.o"))
    };
    match linkable {
        Some(file) => println!("cargo:rustc-link-arg-bin=ish={}", file.display()),
        None => println!("cargo:warning=windres not found: ish.exe is built without its icon"),
    }
}

fn res_to_object(res: &Path, object: &Path) -> Option<PathBuf> {
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    [format!("{arch}-w64-mingw32-windres"), "windres".to_string()]
        .iter()
        .any(|tool| {
            Command::new(tool)
                .args(["-J", "res", "-O", "coff", "-i"])
                .arg(res)
                .arg("-o")
                .arg(object)
                .status()
                .is_ok_and(|s| s.success())
        })
        .then(|| object.to_path_buf())
}

/// The contents of a .res file holding the images of an .ico file as icon number 1.
fn icon_resource(ico: &[u8]) -> Vec<u8> {
    let u16_at = |i: usize| u16::from_le_bytes([ico[i], ico[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([ico[i], ico[i + 1], ico[i + 2], ico[i + 3]]);
    assert_eq!((u16_at(0), u16_at(2)), (0, 1), "{ICON} is not an icon file");

    let mut res = Vec::new();
    push_resource(&mut res, 0, 0, &[]); // an empty entry marks a 32-bit .res file
    let mut group = ico[..6].to_vec();
    for n in 0..u16_at(4) {
        // The directory entry in the file ends with the image's offset, the one in the
        // resource with the number of the RT_ICON resource holding it.
        let entry = 6 + 16 * n as usize;
        let (size, offset) = (u32_at(entry + 8) as usize, u32_at(entry + 12) as usize);
        push_resource(&mut res, RT_ICON, n + 1, &ico[offset..offset + size]);
        group.extend_from_slice(&ico[entry..entry + 12]);
        group.extend_from_slice(&(n + 1).to_le_bytes());
    }
    push_resource(&mut res, RT_GROUP_ICON, 1, &group);
    res
}

/// Appends a RESOURCEHEADER with a numeric type and name, and the data padded to 4 bytes.
fn push_resource(res: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    const HEADER_SIZE: u32 = 32;
    const NUMERIC: u16 = 0xffff;
    res.extend_from_slice(&(data.len() as u32).to_le_bytes());
    res.extend_from_slice(&HEADER_SIZE.to_le_bytes());
    for v in [NUMERIC, kind, NUMERIC, name] {
        res.extend_from_slice(&v.to_le_bytes());
    }
    // Data version, memory flags, language (neutral), version and characteristics.
    res.extend_from_slice(&[0; 16]);
    res.extend_from_slice(data);
    res.resize(res.len().next_multiple_of(4), 0);
}
