//! H.264 Annex B helpers: split NAL units, find SPS/PPS, convert to MP4 (AVCC) framing.

pub const NAL_IDR: u8 = 5;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;
pub const NAL_AUD: u8 = 9;

pub fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |b| b & 0x1F)
}

/// Split an Annex B byte stream into NAL units (without start codes or trailing zeros).
pub fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push((i, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (k, &(_, begin)) in starts.iter().enumerate() {
        let end = starts
            .get(k + 1)
            .map_or(data.len(), |&(code_at, _)| code_at);
        let mut nal = &data[begin..end];
        while let [rest @ .., 0] = nal {
            nal = rest;
        }
        if !nal.is_empty() {
            out.push(nal);
        }
    }
    out
}

/// First SPS and PPS found in the stream, if both are present.
pub fn find_params(data: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let nals = nal_units(data);
    let sps = nals.iter().find(|n| nal_type(n) == NAL_SPS)?;
    let pps = nals.iter().find(|n| nal_type(n) == NAL_PPS)?;
    Some((sps.to_vec(), pps.to_vec()))
}

pub fn contains_idr(data: &[u8]) -> bool {
    nal_units(data).iter().any(|n| nal_type(n) == NAL_IDR)
}

/// Convert one Annex B access unit to AVCC (4-byte big-endian length prefixes).
/// SPS, PPS and access unit delimiters are dropped: they live in the `avcC` box instead.
pub fn to_avcc(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    for nal in nal_units(data) {
        if matches!(nal_type(nal), NAL_SPS | NAL_PPS | NAL_AUD) {
            continue;
        }
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPS: [u8; 4] = [0x67, 0x64, 0x00, 0x28];
    const PPS: [u8; 3] = [0x68, 0xEE, 0x3C];
    const IDR: [u8; 5] = [0x65, 0x88, 0x84, 0x00, 0x33];
    const AUD: [u8; 2] = [0x09, 0xF0];
    const P: [u8; 3] = [0x41, 0x9A, 0x02];

    fn keyframe() -> Vec<u8> {
        let mut v = vec![0, 0, 0, 1];
        v.extend_from_slice(&AUD);
        v.extend_from_slice(&[0, 0, 0, 1]);
        v.extend_from_slice(&SPS);
        v.extend_from_slice(&[0, 0, 1]);
        v.extend_from_slice(&PPS);
        v.extend_from_slice(&[0, 0, 0, 1]);
        v.extend_from_slice(&IDR);
        v
    }

    #[test]
    fn splits_mixed_start_codes() {
        let kf = keyframe();
        let units = nal_units(&kf);
        assert_eq!(units, vec![&AUD[..], &SPS[..], &PPS[..], &IDR[..]]);
    }

    #[test]
    fn trailing_zeros_and_garbage_prefix_are_ignored() {
        let mut v = vec![0xFF, 0x00, 0, 0, 1];
        v.extend_from_slice(&P);
        v.extend_from_slice(&[0, 0, 0, 0, 1]);
        v.extend_from_slice(&IDR);
        v.extend_from_slice(&[0, 0]);
        assert_eq!(nal_units(&v), vec![&P[..], &IDR[..]]);
        assert!(nal_units(&[]).is_empty());
        assert!(nal_units(&[0, 0, 1]).is_empty());
    }

    #[test]
    fn finds_params_and_idr() {
        let kf = keyframe();
        assert_eq!(find_params(&kf), Some((SPS.to_vec(), PPS.to_vec())));
        assert!(contains_idr(&kf));
        let mut pframe = vec![0, 0, 0, 1];
        pframe.extend_from_slice(&P);
        assert_eq!(find_params(&pframe), None);
        assert!(!contains_idr(&pframe));
    }

    #[test]
    fn avcc_drops_params_and_length_prefixes() {
        let avcc = to_avcc(&keyframe());
        let mut expected = vec![0, 0, 0, IDR.len() as u8];
        expected.extend_from_slice(&IDR);
        assert_eq!(avcc, expected);
    }
}
