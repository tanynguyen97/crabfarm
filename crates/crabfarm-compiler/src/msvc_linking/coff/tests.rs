use super::*;

fn object(name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 60];
    bytes[..2].copy_from_slice(&0x8664u16.to_le_bytes());
    bytes[2..4].copy_from_slice(&1u16.to_le_bytes());
    bytes[20..20 + name.len()].copy_from_slice(name);
    put32(&mut bytes, 36, data.len() as u32);
    if !data.is_empty() {
        put32(&mut bytes, 40, 60);
        bytes.extend_from_slice(data);
    }
    bytes
}
fn put32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
fn put16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}
fn relocated_object() -> Vec<u8> {
    let mut bytes = object(b".text", &[0; 4]);
    put32(&mut bytes, 44, 64);
    put16(&mut bytes, 52, 1);
    bytes.extend_from_slice(&[0; 10]);
    put16(&mut bytes, 72, 4); // AMD64 REL32 to symbol zero.
    put32(&mut bytes, 8, 74);
    put32(&mut bytes, 12, 1);
    bytes.extend_from_slice(&[0; 18]);
    bytes[74..78].copy_from_slice(b"func");
    put16(&mut bytes, 86, 1);
    bytes.extend_from_slice(&4u32.to_le_bytes());
    bytes
}

#[test]
fn accepts_standard_coff_sections_symbols_relocations_and_bss() {
    verify(&object(b".text", b"code")).unwrap();
    verify(&relocated_object()).unwrap();
    verify(&object(b".drectve", b"")).unwrap();
    let mut bss = object(b".bss", b"");
    put32(&mut bss, 36, 32);
    put32(&mut bss, 56, 0x80);
    verify(&bss).unwrap();
}

#[test]
fn directives_cannot_hide_in_long_names_case_or_missing_data() {
    for directive in [
        &b"/DEFAULTLIB:companion.lib"[..],
        b"-defaultlib:companion.lib",
        b"/INCLUDE:symbol",
        b"/EXPORT:entry",
        b"\0",
        b" \t\r\n",
    ] {
        let bytes = object(b".drectve", directive);
        assert!(
            verify(&bytes)
                .unwrap_err()
                .to_string()
                .contains("linker directives")
        );
    }
    let mut bytes = object(b"/4", b"/DEFAULTLIB:companion.lib");
    let offset = bytes.len() as u32;
    put32(&mut bytes, 8, offset);
    bytes.extend_from_slice(&13u32.to_le_bytes());
    bytes.extend_from_slice(b".DRECTVE\0");
    assert!(
        verify(&bytes)
            .unwrap_err()
            .to_string()
            .contains("linker directives")
    );
    let mut bss = object(b".drectve", b"");
    put32(&mut bss, 36, 32);
    put32(&mut bss, 56, 0x80);
    assert!(verify(&bss).is_err());
}

#[test]
fn rejects_malformed_headers_counts_offsets_and_table_overlap() {
    let valid = relocated_object();
    for length in 0..valid.len() {
        assert!(verify(&valid[..length]).is_err(), "truncation at {length}");
    }
    for (offset, value) in [
        (8, u32::MAX),
        (12, u32::MAX),
        (36, u32::MAX),
        (40, 20),
        (40, u32::MAX),
        (44, 60),
        (44, u32::MAX),
        (48, 60),
        (56, 0x0100_0000),
        (64, 3),
        (68, 1),
        (92, 3),
        (92, u32::MAX),
    ] {
        let mut bytes = valid.clone();
        put32(&mut bytes, offset, value);
        assert!(verify(&bytes).is_err(), "field {offset}: {value}");
    }
    for (offset, value) in [
        (0, 0x14c),
        (2, 0),
        (2, 4097),
        (16, 1),
        (18, 2),
        (18, 0x2000),
        (52, u16::MAX),
        (54, 1),
        (72, 12),
        (86, 2),
    ] {
        let mut bytes = valid.clone();
        put16(&mut bytes, offset, value);
        assert!(verify(&bytes).is_err(), "field {offset}: {value}");
    }
    let mut aux = valid.clone();
    aux[91] = 1;
    assert!(verify(&aux).is_err());
    let mut symbol_name = valid.clone();
    symbol_name[74..78].fill(0);
    put32(&mut symbol_name, 78, u32::MAX);
    assert!(verify(&symbol_name).is_err());
}

#[test]
fn rejects_auxiliary_symbol_references_and_invalid_long_section_names() {
    let mut bytes = relocated_object();
    bytes.splice(92..92, [0; 18]);
    put32(&mut bytes, 12, 2);
    bytes[91] = 1;
    verify(&bytes).unwrap();
    put32(&mut bytes, 68, 1);
    assert!(verify(&bytes).is_err());
    for name in [&b"/0"[..], b"/4", b"/9999999", b"/bad"] {
        assert!(verify(&object(name, b"code")).is_err());
    }
}

#[test]
fn caps_total_relocation_work_before_parsing_aliased_records() {
    let mut bytes = vec![0; 20 + 17 * 40];
    put16(&mut bytes, 0, 0x8664);
    put16(&mut bytes, 2, 17);
    for index in 0..17 {
        put16(&mut bytes, 20 + index * 40 + 32, u16::MAX);
    }
    assert!(
        verify(&bytes)
            .unwrap_err()
            .to_string()
            .contains("relocation count")
    );
}
