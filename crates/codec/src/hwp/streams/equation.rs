//! EQEDIT (tag 0x0058) — the body of an `eqed` control.
//!
//! ```text
//! u32   property        bit 0: laid out as a line
//! u16   script length   (UTF-16 units)
//! WCHAR script
//! u32   letter size     (HWPUNIT)
//! u32   letter colour   (0x00BBGGRR)
//! i16   baseline        (percent)
//! u16   unknown
//! u16 + WCHAR  version
//! u16 + WCHAR  font name
//! ```
//!
//! The spec stops documenting the tail at different points for different
//! versions, so everything after the script is optional here.

use hwp_transpiler_core::ir::EquationControl;

/// `None` when the record is too short to hold its script.
pub fn parse(data: &[u8]) -> Option<EquationControl> {
    let property = u32::from_le_bytes(data.get(0..4)?.try_into().ok()?);
    let (script, mut at) = wide_string(data, 4)?;
    let mut eq = EquationControl {
        script,
        line_mode: property & 1 != 0,
        ..EquationControl::default()
    };
    if let Some(b) = data.get(at..at + 10) {
        eq.size_hwpu = i32::from_le_bytes(b[0..4].try_into().unwrap());
        eq.color = u32::from_le_bytes(b[4..8].try_into().unwrap());
        eq.baseline = i16::from_le_bytes(b[8..10].try_into().unwrap()) as i32;
        at += 12;
        if let Some((version, next)) = wide_string(data, at) {
            eq.version = Some(version).filter(|s| !s.is_empty());
            eq.font = wide_string(data, next).map(|(f, _)| f).filter(|s| !s.is_empty());
        }
    }
    Some(eq)
}

/// Replace the script in a raw record when it differs, leaving every
/// other field as stored.
pub fn sync_script(data: &mut Vec<u8>, script: &str) {
    let Some((old, end)) = wide_string(data, 4) else { return };
    let units: Vec<u16> = script.encode_utf16().collect();
    if old == script || units.len() > u16::MAX as usize {
        return;
    }
    let mut new = data[..4].to_vec();
    new.extend((units.len() as u16).to_le_bytes());
    new.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    new.extend_from_slice(&data[end..]);
    *data = new;
}

fn wide_string(data: &[u8], at: usize) -> Option<(String, usize)> {
    let len = u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?) as usize;
    let end = at + 2 + len * 2;
    let units: Vec<u16> = data
        .get(at + 2..end)?
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    Some((String::from_utf16_lossy(&units), end))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Record written by rhwp for `math.hwpx`'s first equation.
    fn sample() -> Vec<u8> {
        let wide = |s: &str| {
            let u: Vec<u16> = s.encode_utf16().collect();
            let mut b = (u.len() as u16).to_le_bytes().to_vec();
            b.extend(u.iter().flat_map(|u| u.to_le_bytes()));
            b
        };
        let mut d = vec![0, 0, 0, 0];
        d.extend(wide("x ^{2} over 3"));
        d.extend(1000u32.to_le_bytes());
        d.extend(0x0000_00FFu32.to_le_bytes());
        d.extend(62i16.to_le_bytes());
        d.extend([0, 0]);
        d.extend(wide("Equation Version 60"));
        d.extend(wide("HancomEQN"));
        d
    }

    #[test]
    fn reads_every_field() {
        let eq = parse(&sample()).unwrap();
        assert_eq!(eq.script, "x ^{2} over 3");
        assert_eq!((eq.size_hwpu, eq.color, eq.baseline), (1000, 0xFF, 62));
        assert_eq!(eq.version.as_deref(), Some("Equation Version 60"));
        assert_eq!(eq.font.as_deref(), Some("HancomEQN"));
        assert!(!eq.line_mode);
    }

    #[test]
    fn script_edit_keeps_the_rest() {
        let mut d = sample();
        sync_script(&mut d, "a over b");
        let (was, now) = (parse(&sample()).unwrap(), parse(&d).unwrap());
        assert_eq!(now.script, "a over b");
        assert_eq!(EquationControl { script: was.script.clone(), ..now }, was);
    }

    #[test]
    fn script_only_record_still_parses() {
        let d = [0u8, 0, 0, 0, 1, 0, b'x', 0];
        assert_eq!(parse(&d).unwrap().script, "x");
        assert!(parse(&d[..7]).is_none());
    }
}
