//! A conservative structural prerequisite, never evidence of native provenance.
use anyhow::{Context, Result, ensure};

const MAX_SECTIONS: usize = 4096;
const MAX_SYMBOLS: usize = 1_000_000;
const MAX_RELOCATIONS: usize = 1_000_000;
const MAX_STRINGS: usize = 16 * 1024 * 1024;
const MAX_NAME: usize = 4096;

/// Standard AMD64 COFF only. Bigobj, import objects, PE images and unfamiliar
/// layouts fall back locally. Rust's suffix does not establish object origin.
pub(super) fn verify(bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() <= 256 * 1024 * 1024,
        "COFF object exceeds size limit"
    );
    let header = bytes.get(..20).context("truncated COFF header")?;
    ensure!(u16_at(header, 0) == 0x8664, "unsupported COFF machine/type");
    ensure!(u16_at(header, 16) == 0, "COFF optional header unsupported");
    ensure!(
        u16_at(header, 18) & (0x0002 | 0x2000) == 0,
        "COFF image unsupported"
    );
    let sections = u16_at(header, 2) as usize;
    ensure!(
        (1..=MAX_SECTIONS).contains(&sections),
        "COFF section count exceeds bounds"
    );
    let table_end = 20 + sections * 40;
    let table = bytes
        .get(20..table_end)
        .context("truncated COFF sections")?;
    // Cap work before visiting relocations: overlapping malicious ranges must
    // not make us reparse the same records thousands of times before rejection.
    let relocations: usize = table
        .as_chunks::<40>()
        .0
        .iter()
        .map(|section| u16_at(section, 32) as usize)
        .sum();
    ensure!(
        relocations <= MAX_RELOCATIONS,
        "COFF relocation count exceeds bounds"
    );
    let symbol_offset = u32_at(header, 8) as usize;
    let symbols = u32_at(header, 12) as usize;
    ensure!(symbols <= MAX_SYMBOLS, "COFF symbol count exceeds bounds");
    let mut ranges = vec![(0, table_end)];
    let (symbol_table, strings) = if symbol_offset == 0 {
        ensure!(symbols == 0, "missing COFF symbol table");
        (&b""[..], &b""[..])
    } else {
        let symbol_table = region(bytes, symbol_offset, symbols * 18, table_end, &mut ranges)?;
        let string_offset = symbol_offset
            .checked_add(symbols * 18)
            .context("COFF size overflow")?;
        let length = bytes
            .get(string_offset..)
            .and_then(|tail| tail.get(..4))
            .context("missing COFF string table")?;
        let length = u32_at(length, 0) as usize;
        ensure!(
            (4..=MAX_STRINGS).contains(&length),
            "COFF string table exceeds bounds"
        );
        let strings = region(bytes, string_offset, length, table_end, &mut ranges)?;
        ensure!(
            length == 4 || strings.last() == Some(&0),
            "unterminated COFF strings"
        );
        (symbol_table, strings)
    };
    // Auxiliary symbols occupy real slots but are not independent symbols.
    let mut index = 0;
    let mut primary = vec![false; symbols];
    while index < symbols {
        let symbol = &symbol_table[index * 18..(index + 1) * 18];
        primary[index] = true;
        if symbol[..4] == [0; 4] {
            let offset = u32_at(symbol, 4) as usize;
            ensure!(
                offset >= 4 && offset < strings.len(),
                "invalid COFF symbol name"
            );
        }
        let section = i16::from_le_bytes([symbol[12], symbol[13]]);
        ensure!(
            section >= -2 && section as i32 <= sections as i32,
            "invalid COFF symbol section"
        );
        index += 1 + symbol[17] as usize;
        ensure!(index <= symbols, "truncated COFF auxiliary symbols");
    }
    for section in table.as_chunks::<40>().0 {
        let name = section_name(&section[..8], strings)?;
        let size = u32_at(section, 16) as usize;
        let offset = u32_at(section, 20) as usize;
        let characteristics = u32_at(section, 36);
        // Extended relocation counts have a separate layout; refuse rather than
        // interpreting the sentinel as a count or silently skipping records.
        ensure!(
            characteristics & 0x0100_0000 == 0,
            "extended COFF relocations unsupported"
        );
        let data = if size != 0 && offset == 0 {
            ensure!(
                characteristics & 0x80 != 0 && characteristics & 0x60 == 0,
                "missing COFF section data"
            );
            &b""[..]
        } else {
            region(bytes, offset, size, table_end, &mut ranges)?
        };
        if name.eq_ignore_ascii_case(b".drectve") {
            ensure!(size == 0 || offset != 0, "missing COFF directive data");
            ensure!(data.is_empty(), "COFF linker directives unsupported");
        }
        let relocations = region(
            bytes,
            u32_at(section, 24) as usize,
            u16_at(section, 32) as usize * 10,
            table_end,
            &mut ranges,
        )?;
        for relocation in relocations.as_chunks::<10>().0 {
            ensure!(
                (u32_at(relocation, 0) as usize) < size,
                "invalid COFF relocation offset"
            );
            let symbol = u32_at(relocation, 4) as usize;
            ensure!(
                primary.get(symbol) == Some(&true),
                "invalid COFF relocation symbol"
            );
            let width = match u16_at(relocation, 8) {
                0 => 0,
                1 => 8,
                2..=9 | 11 => 4,
                10 => 2,
                _ => anyhow::bail!("unsupported COFF relocation type"),
            };
            ensure!(
                (u32_at(relocation, 0) as usize)
                    .checked_add(width)
                    .is_some_and(|end| end <= size),
                "COFF relocation exceeds section"
            );
        }
        let lines = u16_at(section, 34) as usize;
        // Obsolete line records have additional symbol/address semantics.
        ensure!(
            lines == 0 && u32_at(section, 28) == 0,
            "COFF line records unsupported"
        );
    }
    ranges.sort_unstable();
    ensure!(
        ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "overlapping COFF tables/sections"
    );
    Ok(())
}

fn region<'a>(
    bytes: &'a [u8],
    offset: usize,
    length: usize,
    minimum: usize,
    ranges: &mut Vec<(usize, usize)>,
) -> Result<&'a [u8]> {
    if length == 0 {
        ensure!(
            offset == 0 || (offset >= minimum && offset <= bytes.len()),
            "invalid empty COFF range"
        );
        return Ok(&[]);
    }
    ensure!(offset >= minimum, "COFF range overlaps headers");
    let end = offset.checked_add(length).context("COFF size overflow")?;
    let data = bytes.get(offset..end).context("truncated COFF range")?;
    ranges.push((offset, end));
    Ok(data)
}

fn section_name<'a>(name: &'a [u8], strings: &'a [u8]) -> Result<&'a [u8]> {
    let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
    if let Some(offset) = name.strip_prefix(b"/") {
        ensure!(
            !offset.is_empty() && offset.iter().all(u8::is_ascii_digit),
            "invalid COFF section name"
        );
        let offset: usize = std::str::from_utf8(offset)?.parse()?;
        ensure!(offset >= 4, "invalid COFF string offset");
        let tail = strings
            .get(offset..)
            .context("invalid COFF string offset")?;
        let length = tail
            .iter()
            .take(MAX_NAME + 1)
            .position(|b| *b == 0)
            .context("COFF section name exceeds bounds")?;
        Ok(&tail[..length])
    } else {
        Ok(name)
    }
}

// Callers pass fixed-size header, section, symbol or relocation records.
fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}
fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[cfg(test)]
mod tests;
