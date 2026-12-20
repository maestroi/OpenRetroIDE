use super::{z80_register_descriptors, Z80_ARCHITECTURE_ID};
use retro_api::*;
use retro_platform::*;

pub struct Z80Architecture;

impl ArchitectureAdapter for Z80Architecture {
    fn descriptor(&self) -> ArchitectureDescriptor {
        ArchitectureDescriptor {
            id: ArchitectureId::new(Z80_ARCHITECTURE_ID),
            name: "Zilog Z80".into(),
            address_bits: 16,
            registers: z80_register_descriptors(),
        }
    }

    fn disassemble(
        &self,
        bytes: &[u8],
        address: u64,
    ) -> Result<Vec<DisassembledInstruction>, SessionError> {
        let mut out = Vec::new();
        let mut offset = 0usize;
        while offset < bytes.len() {
            let slice = &bytes[offset..];
            let len = len_of(slice).min(slice.len());
            let (text, target) = decode(slice, address + offset as u64);
            out.push(DisassembledInstruction {
                address: address + offset as u64,
                bytes: slice[..len].to_vec(),
                text,
                target,
                source: None,
            });
            offset += len;
        }
        Ok(out)
    }

    fn instruction_length(&self, bytes: &[u8]) -> Option<usize> {
        if bytes.is_empty() {
            None
        } else {
            Some(len_of(bytes).min(bytes.len()))
        }
    }
}

fn z80_reg8(r: u8) -> &'static str {
    ["B", "C", "D", "E", "H", "L", "(HL)", "A"][usize::from(r & 7)]
}

fn z80_rp(rp: u8) -> &'static str {
    ["BC", "DE", "HL", "SP"][usize::from(rp & 3)]
}

fn z80_cond(cc: u8) -> &'static str {
    ["NZ", "Z", "NC", "C", "PO", "PE", "P", "M"][usize::from(cc & 7)]
}

fn alu_prefix(i: u8) -> &'static str {
    [
        "ADD A, ", "ADC A, ", "SUB ", "SBC A, ", "AND ", "XOR ", "OR ", "CP ",
    ][usize::from(i & 7)]
}

fn base_len(op: u8) -> usize {
    match op {
        0x01 | 0x11 | 0x21 | 0x31 | 0x22 | 0x2A | 0x32 | 0x3A | 0xC2 | 0xC3 | 0xC4 | 0xCA
        | 0xCC | 0xCD | 0xD2 | 0xD4 | 0xDA | 0xDC | 0xE2 | 0xE4 | 0xEA | 0xEC | 0xF2 | 0xF4
        | 0xFA | 0xFC => 3,
        0x10 | 0x18 | 0x20 | 0x28 | 0x30 | 0x38 => 2,
        0x06 | 0x0E | 0x16 | 0x1E | 0x26 | 0x2E | 0x36 | 0x3E | 0xC6 | 0xCE | 0xD6 | 0xDE
        | 0xE6 | 0xEE | 0xF6 | 0xFE | 0xD3 | 0xDB => 2,
        0xCB | 0xED => 2,
        _ => 1,
    }
}

fn len_of(bytes: &[u8]) -> usize {
    let Some(&op) = bytes.first() else {
        return 1;
    };
    match op {
        0xDD | 0xFD => {
            let Some(&op2) = bytes.get(1) else {
                return 1;
            };
            if op2 == 0xCB {
                return 4.min(bytes.len());
            }
            if op2 == 0xED {
                return 3.min(bytes.len());
            }
            if op2 == 0x36 {
                return 4.min(bytes.len());
            }
            let has_disp = matches!(
                op2,
                0x34 | 0x35 | 0x46 | 0x4E | 0x56 | 0x5E | 0x66 | 0x6E | 0x70
                    ..=0x75 | 0x77 | 0x7E | 0x86 | 0x8E | 0x96 | 0x9E | 0xA6 | 0xAE | 0xB6 | 0xBE
            );
            if has_disp {
                (2 + base_len(op2)).min(bytes.len())
            } else {
                (1 + base_len(op2)).min(bytes.len())
            }
        }
        0xED => {
            let Some(&sub) = bytes.get(1) else {
                return 1;
            };
            if matches!(sub, 0x43 | 0x4B | 0x53 | 0x5B | 0x63 | 0x6B | 0x73 | 0x7B) {
                4.min(bytes.len())
            } else {
                2.min(bytes.len())
            }
        }
        0xCB => 2.min(bytes.len()),
        _ => base_len(op).min(bytes.len()),
    }
}

fn cond_char(cc: u8) -> &'static str {
    z80_cond(cc)
}

fn fmt_disp(idx: &str, d: u8) -> String {
    let v = i8::from_ne_bytes([d]);
    if v >= 0 {
        format!("({idx}+{v})")
    } else {
        format!("({idx}{v})")
    }
}

fn decode(bytes: &[u8], address: u64) -> (String, Option<u64>) {
    let op = bytes.first().copied().unwrap_or(0);
    match op {
        0xDD => decode_indexed(bytes, address, 'X'),
        0xFD => decode_indexed(bytes, address, 'Y'),
        0xCB => decode_cb(bytes, address, None),
        0xED => decode_ed(bytes, address),
        _ => decode_base(bytes, address),
    }
}

fn decode_base(bytes: &[u8], address: u64) -> (String, Option<u64>) {
    let op = bytes.first().copied().unwrap_or(0);
    let b1 = bytes.get(1).copied().unwrap_or(0);
    let b2 = bytes.get(2).copied().unwrap_or(0);
    let nn = u16::from_le_bytes([b1, b2]);
    let rel = |off: u8| -> u64 {
        let target = (address as i64 + 2 + i64::from(off as i8)) as u16;
        u64::from(target)
    };
    let (text, target) = match op {
        0x00 => ("NOP".into(), None),
        0x01 | 0x11 | 0x21 | 0x31 => (format!("LD {}, 0x{nn:04x}", z80_rp((op >> 4) & 3)), None),
        0x02 => ("LD (BC), A".into(), None),
        0x12 => ("LD (DE), A".into(), None),
        0x0A => ("LD A, (BC)".into(), None),
        0x1A => ("LD A, (DE)".into(), None),
        0x03 | 0x13 | 0x23 | 0x33 => (format!("INC {}", z80_rp((op >> 4) & 3)), None),
        0x0B | 0x1B | 0x2B | 0x3B => (format!("DEC {}", z80_rp((op >> 4) & 3)), None),
        0x04 | 0x0C | 0x14 | 0x1C | 0x24 | 0x2C | 0x34 | 0x3C => {
            (format!("INC {}", z80_reg8((op >> 3) & 7)), None)
        }
        0x05 | 0x0D | 0x15 | 0x1D | 0x25 | 0x2D | 0x35 | 0x3D => {
            (format!("DEC {}", z80_reg8((op >> 3) & 7)), None)
        }
        0x06 | 0x0E | 0x16 | 0x1E | 0x26 | 0x2E | 0x36 | 0x3E => {
            (format!("LD {}, 0x{b1:02x}", z80_reg8((op >> 3) & 7)), None)
        }
        0x07 => ("RLCA".into(), None),
        0x0F => ("RRCA".into(), None),
        0x17 => ("RLA".into(), None),
        0x1F => ("RRA".into(), None),
        0x08 => ("EX AF, AF'".into(), None),
        0x09 | 0x19 | 0x29 | 0x39 => (format!("ADD HL, {}", z80_rp((op >> 4) & 3)), None),
        0x10 => (format!("DJNZ 0x{:04x}", rel(b1)), Some(rel(b1))),
        0x18 => (format!("JR 0x{:04x}", rel(b1)), Some(rel(b1))),
        0x20 | 0x28 | 0x30 | 0x38 => {
            let cc = match op {
                0x20 => "NZ",
                0x28 => "Z",
                0x30 => "NC",
                _ => "C",
            };
            (format!("JR {cc}, 0x{:04x}", rel(b1)), Some(rel(b1)))
        }
        0x22 => (format!("LD (0x{nn:04x}), HL"), None),
        0x2A => (format!("LD HL, (0x{nn:04x})"), None),
        0x32 => (format!("LD (0x{nn:04x}), A"), None),
        0x3A => (format!("LD A, (0x{nn:04x})"), None),
        0x27 => ("DAA".into(), None),
        0x2F => ("CPL".into(), None),
        0x37 => ("SCF".into(), None),
        0x3F => ("CCF".into(), None),
        0x40..=0x7F if op != 0x76 => (
            format!("LD {}, {}", z80_reg8((op >> 3) & 7), z80_reg8(op & 7)),
            None,
        ),
        0x76 => ("HALT".into(), None),
        0x80..=0xBF => (
            format!("{}{}", alu_prefix((op >> 3) & 7), z80_reg8(op & 7)),
            None,
        ),
        0xC0..=0xF8 if op & 0xC7 == 0xC0 => (format!("RET {}", cond_char((op >> 3) & 7)), None),
        0xC2 | 0xCA | 0xD2 | 0xDA | 0xE2 | 0xEA | 0xF2 | 0xFA => (
            format!("JP {}, 0x{nn:04x}", cond_char((op >> 3) & 7)),
            Some(u64::from(nn)),
        ),
        0xC4 | 0xCC | 0xD4 | 0xDC | 0xE4 | 0xEC | 0xF4 | 0xFC => (
            format!("CALL {}, 0x{nn:04x}", cond_char((op >> 3) & 7)),
            Some(u64::from(nn)),
        ),
        0xC3 => (format!("JP 0x{nn:04x}"), Some(u64::from(nn))),
        0xCD => (format!("CALL 0x{nn:04x}"), Some(u64::from(nn))),
        0xC6 | 0xCE | 0xD6 | 0xDE | 0xE6 | 0xEE | 0xF6 | 0xFE => (
            format!("{}{}0x{b1:02x}", alu_prefix((op >> 3) & 7), ""),
            None,
        ),
        0xC9 => ("RET".into(), None),
        0xD3 => (format!("OUT (0x{b1:02x}), A"), None),
        0xDB => (format!("IN A, (0x{b1:02x})"), None),
        0xD9 => ("EXX".into(), None),
        0xE3 => ("EX (SP), HL".into(), None),
        0xE9 => ("JP (HL)".into(), None),
        0xEB => ("EX DE, HL".into(), None),
        0xF3 => ("DI".into(), None),
        0xF9 => ("LD SP, HL".into(), None),
        0xFB => ("EI".into(), None),
        0xC7 | 0xCF | 0xD7 | 0xDF | 0xE7 | 0xEF | 0xF7 | 0xFF => {
            (format!("RST 0x{:02x}", op & 0x38), None)
        }
        _ => (format!("DB 0x{op:02x}"), None),
    };
    (text, target)
}

fn decode_cb(bytes: &[u8], _address: u64, indexed: Option<(char, u8)>) -> (String, Option<u64>) {
    let (op, operand) = if let Some((idx_char, d)) = indexed {
        let idx = if idx_char == 'X' { "IX" } else { "IY" };
        (bytes.get(3).copied().unwrap_or(0), fmt_disp(idx, d))
    } else {
        let op = bytes.get(1).copied().unwrap_or(0);
        (op, z80_reg8(op & 7).to_string())
    };
    let text = match op & 0xC0 {
        0x00 => {
            let name =
                ["RLC", "RRC", "RL", "RR", "SLA", "SRA", "SLL", "SRL"][usize::from((op >> 3) & 7)];
            format!("{name} {operand}")
        }
        0x40 => format!("BIT {}, {operand}", (op >> 3) & 7),
        0x80 => format!("RES {}, {operand}", (op >> 3) & 7),
        _ => format!("SET {}, {operand}", (op >> 3) & 7),
    };
    (text, None)
}

fn decode_ed(bytes: &[u8], _address: u64) -> (String, Option<u64>) {
    let op = bytes.get(1).copied().unwrap_or(0);
    let b1 = bytes.get(2).copied().unwrap_or(0);
    let b2 = bytes.get(3).copied().unwrap_or(0);
    let nn = u16::from_le_bytes([b1, b2]);
    let text = match op {
        0x43 | 0x53 | 0x63 | 0x73 => {
            format!("LD (0x{nn:04x}), {}", z80_rp((op >> 4) & 3))
        }
        0x4B | 0x5B | 0x6B | 0x7B => {
            format!("LD {}, (0x{nn:04x})", z80_rp((op >> 4) & 3))
        }
        0x42 | 0x52 | 0x62 | 0x72 => {
            format!("SBC HL, {}", z80_rp((op >> 4) & 3))
        }
        0x4A | 0x5A | 0x6A | 0x7A => {
            format!("ADC HL, {}", z80_rp((op >> 4) & 3))
        }
        0x44 => "NEG".into(),
        0x45 => "RETN".into(),
        0x46 => "IM 0".into(),
        0x47 => "LD I, A".into(),
        0x4D => "RETI".into(),
        0x4F => "LD R, A".into(),
        0x56 => "IM 1".into(),
        0x57 => "LD A, I".into(),
        0x5E => "IM 2".into(),
        0x5F => "LD A, R".into(),
        0x67 => "RRD".into(),
        0x6F => "RLD".into(),
        0xA0 => "LDI".into(),
        0xA1 => "CPI".into(),
        0xA8 => "LDD".into(),
        0xA9 => "CPD".into(),
        0xB0 => "LDIR".into(),
        0xB1 => "CPIR".into(),
        0xB8 => "LDDR".into(),
        0xB9 => "CPDR".into(),
        _ if op & 0xC7 == 0x40 => {
            let r = (op >> 3) & 7;
            if r == 6 {
                "IN (C)".into()
            } else {
                format!("IN {}, (C)", z80_reg8(r))
            }
        }
        _ if op & 0xC7 == 0x41 => {
            let r = (op >> 3) & 7;
            if r == 6 {
                "OUT (C), 0".into()
            } else {
                format!("OUT (C), {}", z80_reg8(r))
            }
        }
        _ => format!("DB 0xED, 0x{op:02x}"),
    };
    (text, None)
}

fn decode_indexed(bytes: &[u8], address: u64, idx_char: char) -> (String, Option<u64>) {
    let op = bytes.get(1).copied().unwrap_or(0);
    let idx = if idx_char == 'X' { "IX" } else { "IY" };
    let idxh = if idx_char == 'X' { "IXH" } else { "IYH" };
    let ixl = if idx_char == 'X' { "IXL" } else { "IYL" };
    let prefix_byte = if idx_char == 'X' { 0xDD } else { 0xFD };
    if op == 0xCB {
        let d = bytes.get(2).copied().unwrap_or(0);
        return decode_cb(bytes, address, Some((idx_char, d)));
    }
    let b1 = bytes.get(2).copied().unwrap_or(0);
    let b2 = bytes.get(3).copied().unwrap_or(0);
    let nn = u16::from_le_bytes([b1, b2]);
    let disp = fmt_disp(idx, b1);
    let half = |r: u8| -> &'static str {
        match r {
            4 => idxh,
            5 => ixl,
            _ => z80_reg8(r),
        }
    };
    let text = match op {
        0x21 => format!("LD {idx}, 0x{nn:04x}"),
        0x22 => format!("LD (0x{nn:04x}), {idx}"),
        0x2A => format!("LD {idx}, (0x{nn:04x})"),
        0x23 => format!("INC {idx}"),
        0x2B => format!("DEC {idx}"),
        0x09 => format!("ADD {idx}, BC"),
        0x19 => format!("ADD {idx}, DE"),
        0x29 => format!("ADD {idx}, {idx}"),
        0x39 => format!("ADD {idx}, SP"),
        0x34 => format!("INC {disp}"),
        0x35 => format!("DEC {disp}"),
        0x36 => format!("LD {disp}, 0x{b2:02x}"),
        0xE1 => format!("POP {idx}"),
        0xE5 => format!("PUSH {idx}"),
        0xE3 => format!("EX (SP), {idx}"),
        0xE9 => format!("JP ({idx})"),
        0xF9 => format!("LD SP, {idx}"),
        0x76 => "NOP".into(),
        _ if op & 0xC7 == 0x46 => {
            format!("LD {}, {disp}", z80_reg8((op >> 3) & 7))
        }
        _ if op & 0xF8 == 0x70 && op != 0x76 => {
            format!("LD {disp}, {}", z80_reg8(op & 7))
        }
        _ if op & 0xC0 == 0x80 => {
            let pre = alu_prefix((op >> 3) & 7);
            let rm = op & 7;
            if rm == 6 {
                format!("{pre}{disp}")
            } else {
                format!("{pre}{}", half(rm))
            }
        }
        _ if op & 0xC0 == 0x40 && op != 0x76 => {
            format!("LD {}, {}", half((op >> 3) & 7), half(op & 7))
        }
        _ => format!("DB 0x{prefix_byte:02x}, 0x{op:02x}"),
    };
    (text, None)
}
