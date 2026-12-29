//! Compare both registered TSF images without loading a DLL or changing Windows.
//! Keep the same narrow build-only exclusions as quicker/KunkunTsfStatus.cs.
use super::*;
use serde_json::{Value, json};

impl Deployment {
    pub(super) fn component_status(&self) -> Result<Value> {
        let status = self.uninstall_status()?;
        if status.foreign_registration {
            return Ok(
                json!({"repair":false,"message":"当前注册属于另一份困困输入法，请从原安装目录检查组件。"}),
            );
        }
        if !status.machine_needed {
            return Ok(
                json!({"repair":false,"message":"尚未注册。需要使用时，请点「注册输入法」。"}),
            );
        }
        let mut issues = Vec::new();
        for dll in &self.dlls {
            let source = fs::read(&dll.source)
                .with_context(|| format!("安装包缺少{}组件，请重新解压完整程序包。", dll.label))?;
            ensure!(
                pe_machine(&source) == Some(dll.machine_type),
                "安装包的{}组件格式无效，请重新解压完整程序包。",
                dll.label
            );
            let Some(registered) = dll.registered_path()? else {
                issues.push(format!("{}未注册", dll.label));
                continue;
            };
            match fs::read(&registered) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    issues.push(format!("{}文件缺失", dll.label))
                }
                Err(e) => return Err(e).with_context(|| format!("无法读取{}系统组件", dll.label)),
                Ok(current) => {
                    if !same_component(current, source) {
                        issues.push(format!("{}组件版本不一致", dll.label))
                    }
                }
            }
        }
        if issues.is_empty() && !self.registered()? {
            issues.push("输入法注册信息不完整".to_owned());
        }
        if issues.is_empty() {
            Ok(json!({"repair":false, "message":"64 位和 32 位组件均已注册，与当前程序包一致。"}))
        } else {
            Ok(
                json!({"repair":true,"message":format!("{}。修复需要管理员授权。",issues.join("、"))}),
            )
        }
    }
}

fn same_component(mut current: Vec<u8>, mut source: Vec<u8>) -> bool {
    current == source
        || (current.len() == source.len()
            && normalize(&mut current).is_some()
            && normalize(&mut source).is_some()
            && current == source)
}

fn word(data: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?) as usize)
}
fn dword(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize)
}
fn wide_offset(data: &[u8], text: &str) -> Option<usize> {
    let pattern: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    data.windows(pattern.len()).position(|w| w == pattern)
}

// A compiler timestamp in a log string is not a functional DLL change. Only
// accept the exact two compiler date/time fields immediately before our marker.
fn mask_log_stamp(section: &mut [u8]) {
    let Some(end) = wide_offset(section, "DllMain PROCESS_ATTACH pid=") else {
        return;
    };
    if end < 48 {
        return;
    }
    let prefix = &mut section[end - 48..end];
    let Some(date_end) = prefix.iter().rposition(|&b| b != 0).map(|i| i + 1) else {
        return;
    };
    if date_end < 20 || date_end == prefix.len() {
        return;
    }
    let date_start = date_end - 11;
    let date = &prefix[date_start..date_end];
    if !date[0].is_ascii_uppercase()
        || !date[1..3].iter().all(u8::is_ascii_lowercase)
        || date[3] != b' '
        || !(date[4].is_ascii_digit() || date[4] == b' ')
        || !date[5].is_ascii_digit()
        || date[6] != b' '
        || !date[7..].iter().all(u8::is_ascii_digit)
    {
        return;
    }
    let Some(time_end) = prefix[..date_start]
        .iter()
        .rposition(|&b| b != 0)
        .map(|i| i + 1)
    else {
        return;
    };
    if time_end < 8 || time_end == date_start {
        return;
    }
    let time = &prefix[time_end - 8..time_end];
    if !time.iter().enumerate().all(|(i, &b)| {
        if i == 2 || i == 5 {
            b == b':'
        } else {
            b.is_ascii_digit()
        }
    }) {
        return;
    }
    prefix[time_end - 8..time_end].fill(0);
    prefix[date_start..date_end].fill(0);
}

// All other bytes, including code, imports, icons and unrecognised layouts,
// must match. Failure to parse a differing image never marks it up to date.
fn normalize(image: &mut [u8]) -> Option<()> {
    pe_machine(image)?;
    let coff = dword(image, 0x3c)? + 4;
    let sections = word(image, coff + 2)?;
    let optional = coff + 20;
    let table = optional + word(image, coff + 16)?;
    let directories = optional
        + match word(image, optional)? {
            0x10b => 96,
            0x20b => 112,
            _ => return None,
        };
    if directories + 56 > table {
        return None;
    }
    let debug_rva = dword(image, directories + 48)?;
    let debug_len = dword(image, directories + 52)?;
    image.get_mut(coff + 4..coff + 8)?.fill(0);
    image.get_mut(optional + 64..optional + 68)?.fill(0);
    for i in 0..sections {
        let at = table + 40 * i;
        let name: [u8; 8] = image.get(at..at + 8)?.try_into().ok()?;
        let rva = dword(image, at + 12)?;
        let size = dword(image, at + 16)?;
        let raw = dword(image, at + 20)?;
        let bytes = image.get_mut(raw..raw + size)?;
        if debug_len > 0 && (rva..rva + size).contains(&debug_rva) {
            let off = debug_rva - rva;
            for entry in bytes.get_mut(off..off + debug_len)?.chunks_exact_mut(28) {
                entry[4..8].fill(0);
            }
        }
        if name == *b".rdata\0\0" {
            mask_log_stamp(bytes);
        } else if name == *b".rsrc\0\0\0"
            && let Some(key) = wide_offset(bytes, "VS_VERSION_INFO\0")
        {
            let start = key.checked_sub(6)?;
            let end = start + word(bytes, start)?;
            let fixed = (key + 32 + 3) & !3;
            if fixed + 52 <= end && dword(bytes, fixed)? == 0xfeef04bd {
                bytes.get_mut(start..end)?.fill(0);
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn component_comparison_keeps_real_changes() {
        let mut a = vec![0; 512];
        a[0..2].copy_from_slice(b"MZ");
        a[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
        a[64..68].copy_from_slice(b"PE\0\0");
        a[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        a[70..72].copy_from_slice(&1u16.to_le_bytes());
        a[84..86].copy_from_slice(&240u16.to_le_bytes());
        a[86..88].copy_from_slice(&0x2000u16.to_le_bytes());
        a[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        a[328..336].copy_from_slice(b".text\0\0\0");
        a[344..348].copy_from_slice(&128u32.to_le_bytes());
        a[348..352].copy_from_slice(&384u32.to_le_bytes());
        let mut b = a.clone();
        b[72] = 9;
        b[152] = 5;
        assert!(same_component(a.clone(), b.clone()));
        b[400] = 1;
        assert!(!same_component(a, b));
        assert!(!same_component(vec![1, 2], vec![1, 3]));
    }
    #[test]
    fn component_stamp_requires_known_log_marker() {
        let mut raw = vec![0; 48];
        raw[24..32].copy_from_slice(b"03:44:12");
        raw[34..45].copy_from_slice(b"Dec  9 2026");
        mask_log_stamp(&mut raw);
        assert_eq!(&raw[24..32], b"03:44:12");
        raw.extend(
            "DllMain PROCESS_ATTACH pid="
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        mask_log_stamp(&mut raw);
        assert!(raw[..48].iter().all(|&b| b == 0));
    }
}
