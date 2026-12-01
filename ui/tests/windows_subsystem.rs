#![cfg(windows)]

#[test]
fn ui_executable_uses_windows_gui_subsystem() {
    let executable =
        std::fs::read(env!("CARGO_BIN_EXE_crabfarm-ui")).expect("read the built UI executable");
    assert_eq!(&executable[..2], b"MZ");
    let pe_offset = u32::from_le_bytes(executable[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(&executable[pe_offset..pe_offset + 4], b"PE\0\0");
    // Subsystem is at offset 68 in both PE32 and PE32+ optional headers,
    // following the four-byte PE signature and 20-byte COFF header.
    let subsystem_offset = pe_offset + 4 + 20 + 68;
    let subsystem = u16::from_le_bytes(
        executable[subsystem_offset..subsystem_offset + 2]
            .try_into()
            .unwrap(),
    );
    assert_eq!(
        subsystem, 2,
        "UI must use Windows GUI, not console, subsystem"
    );
}
