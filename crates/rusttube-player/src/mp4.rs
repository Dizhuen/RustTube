//! Pure-Rust ISOBMFF (MP4 & YouTube DASH fMP4) demuxer with H.264 AVCC->Annex-B and AAC->ADTS conversion.

#[derive(Debug, Clone)]
pub struct AvcConfig { pub width: u32, pub height: u32, pub nalu_length_size: usize, pub sps: Vec<Vec<u8>>, pub pps: Vec<Vec<u8>> }
#[derive(Debug, Clone)]
pub struct AacConfig { pub object_type: u8, pub sample_rate_index: u8, pub sample_rate: u32, pub channels: u8 }
#[derive(Debug, Clone)]
pub struct Mp4Sample { pub offset: u64, pub size: u32, pub pts_secs: f64, pub dts_secs: f64, pub duration_secs: f64, pub is_keyframe: bool, pub is_video: bool }
#[derive(Debug, Clone)]
pub struct SidxSegment { pub byte_offset: u64, pub byte_size: u64, pub start_secs: f64, pub duration_secs: f64 }

#[derive(Debug, Clone, Default)]
pub struct Mp4TrackInfo {
    pub track_id: u32, pub timescale: u32, pub is_video: bool,
    pub avc: Option<AvcConfig>, pub aac: Option<AacConfig>,
    pub default_sample_duration: u32, pub default_sample_size: u32,
    pub samples: Vec<Mp4Sample>,
}

#[derive(Debug, Clone, Default)]
pub struct Mp4Init { pub video: Option<Mp4TrackInfo>, pub audio: Option<Mp4TrackInfo>, pub segments: Vec<SidxSegment>, pub is_fragmented: bool }

const AAC_RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

fn be16(b: &[u8], o: usize) -> u16 { if o + 2 > b.len() { 0 } else { u16::from_be_bytes([b[o], b[o + 1]]) } }
fn be32(b: &[u8], o: usize) -> u32 { if o + 4 > b.len() { 0 } else { u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) } }
fn be64(b: &[u8], o: usize) -> u64 { if o + 8 > b.len() { 0 } else { u64::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3], b[o + 4], b[o + 5], b[o + 6], b[o + 7]]) } }

const MAX_MP4_SAMPLES: usize = 500_000;
const MAX_TRUN_SAMPLES: usize = 100_000;

pub struct BoxIter<'a> { data: &'a [u8], pos: usize, base_offset: u64 }
impl<'a> BoxIter<'a> { pub fn new(data: &'a [u8], base_offset: u64) -> Self { Self { data, pos: 0, base_offset } } }
impl<'a> Iterator for BoxIter<'a> {
    type Item = ([u8; 4], &'a [u8], u64);
    fn next(&mut self) -> Option<Self::Item> {
        if self.pos + 8 > self.data.len() { return None; }
        let start = self.pos;
        let raw_size = be32(self.data, start) as u64;
        let kind: [u8; 4] = [self.data[start + 4], self.data[start + 5], self.data[start + 6], self.data[start + 7]];
        let (header, total) = if raw_size == 1 {
            if start + 16 > self.data.len() { return None; }
            (16usize, be64(self.data, start + 8))
        } else if raw_size == 0 { (8usize, (self.data.len() - start) as u64) }
        else if raw_size < 8 { return None; }
        else { (8usize, raw_size) };
        let body_start = start.checked_add(header)?;
        let end_u64 = match (start as u64).checked_add(total) {
            Some(v) => v.min(self.data.len() as u64),
            None => return None,
        };
        let end = end_u64 as usize;
        if end < body_start || end > self.data.len() { return None; }
        let abs = self.base_offset.checked_add(start as u64)?;
        self.pos = end;
        Some((kind, &self.data[body_start..end], abs))
    }
}

pub fn parse_init(data: &[u8]) -> Mp4Init {
    let mut init = Mp4Init::default();
    let mut trex_defaults: Vec<(u32, u32, u32)> = Vec::new();
    for (kind, body, abs_off) in BoxIter::new(data, 0) {
        if &kind == b"moov" {
            for (ck, cb, _) in BoxIter::new(body, abs_off + 8) {
                if &ck == b"trak" {
                    if let Some(tr) = parse_trak(cb) {
                        if tr.is_video && init.video.is_none() { init.video = Some(tr); }
                        else if !tr.is_video && init.audio.is_none() { init.audio = Some(tr); }
                    }
                } else if &ck == b"mvex" {
                    init.is_fragmented = true;
                    for (mk, mb, _) in BoxIter::new(cb, 0) {
                        if &mk == b"trex" && mb.len() >= 20 { trex_defaults.push((be32(mb, 4), be32(mb, 12), be32(mb, 16))); }
                    }
                }
            }
        } else if &kind == b"sidx" {
            let hdr_sz = if abs_off as usize + 4 <= data.len() && be32(data, abs_off as usize) == 1 { 16u64 } else { 8u64 };
            let box_end = abs_off + hdr_sz + body.len() as u64;
            parse_sidx(body, box_end, &mut init.segments);
            init.is_fragmented = true;
        }
    }
    for (tid, dur, sz) in trex_defaults {
        if let Some(ref mut v) = init.video { if v.track_id == tid || v.track_id == 0 { v.default_sample_duration = dur; v.default_sample_size = sz; } }
        if let Some(ref mut a) = init.audio { if a.track_id == tid || a.track_id == 0 { a.default_sample_duration = dur; a.default_sample_size = sz; } }
    }
    init
}

fn parse_sidx(body: &[u8], box_end: u64, out: &mut Vec<SidxSegment>) {
    if body.len() < 12 { return; }
    let version = body[0];
    let timescale = be32(body, 8).max(1) as f64;
    let (earliest, first_off, ref_off) = if version == 0 {
        if body.len() < 24 { return; }
        (be32(body, 12) as u64, be32(body, 16) as u64, 20usize)
    } else {
        if body.len() < 32 { return; }
        (be64(body, 12), be64(body, 20), 28usize)
    };
    let count = (be16(body, ref_off + 2) as usize).min(MAX_MP4_SAMPLES);
    let mut cur_byte = match box_end.checked_add(first_off) {
        Some(v) => v,
        None => return,
    };
    let mut cur_time = earliest as f64 / timescale;
    let mut p = ref_off + 4;
    for _ in 0..count {
        if p + 12 > body.len() { break; }
        let sz = (be32(body, p) & 0x7FFF_FFFF) as u64;
        let dur = be32(body, p + 4) as f64 / timescale;
        out.push(SidxSegment { byte_offset: cur_byte, byte_size: sz, start_secs: cur_time, duration_secs: dur });
        cur_byte = match cur_byte.checked_add(sz) { Some(v) => v, None => break };
        cur_time += dur;
        p += 12;
    }
}

fn parse_trak(trak: &[u8]) -> Option<Mp4TrackInfo> {
    let mut info = Mp4TrackInfo::default();
    let mut handler = [0u8; 4];
    for (k, b, _) in BoxIter::new(trak, 0) {
        if &k == b"tkhd" && b.len() >= 20 { info.track_id = if b[0] == 1 && b.len() >= 24 { be32(b, 20) } else { be32(b, 12) }; }
        else if &k == b"mdia" {
            for (mk, mb, _) in BoxIter::new(b, 0) {
                if &mk == b"mdhd" && mb.len() >= 16 { info.timescale = if mb[0] == 1 && mb.len() >= 24 { be32(mb, 20) } else { be32(mb, 12) }; }
                else if &mk == b"hdlr" && mb.len() >= 12 { handler.copy_from_slice(&mb[8..12]); }
                else if &mk == b"minf" {
                    for (ik, ib, _) in BoxIter::new(mb, 0) { if &ik == b"stbl" { parse_stbl(ib, &mut info); } }
                }
            }
        }
    }
    if &handler == b"vide" { info.is_video = true; for s in &mut info.samples { s.is_video = true; } Some(info) }
    else if &handler == b"soun" { info.is_video = false; for s in &mut info.samples { s.is_video = false; } Some(info) }
    else { None }
}

fn parse_stbl(stbl: &[u8], info: &mut Mp4TrackInfo) {
    let (mut stts, mut stsc, mut stsz, mut stco, mut stss, mut ctts) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (k, b, _) in BoxIter::new(stbl, 0) {
        match &k {
            b"stsd" if b.len() >= 16 => {
                for (ek, eb, _) in BoxIter::new(&b[8..], 0) {
                    if (&ek == b"avc1" || &ek == b"avc3") && eb.len() >= 78 {
                        let (width, height) = (be16(eb, 24) as u32, be16(eb, 26) as u32);
                        for (sk, sb, _) in BoxIter::new(&eb[78..], 0) { if &sk == b"avcC" { info.avc = parse_avcc(sb, width, height); } }
                    } else if &ek == b"mp4a" && eb.len() >= 28 {
                        let channels = be16(eb, 16).max(1) as u8;
                        let sample_rate = be16(eb, 24) as u32;
                        let mut aac = AacConfig { object_type: 2, sample_rate_index: rate_to_index(sample_rate), sample_rate: if sample_rate > 0 { sample_rate } else { 44100 }, channels };
                        for (sk, sb, _) in BoxIter::new(&eb[28..], 0) { if &sk == b"esds" { if let Some(parsed) = parse_esds_aac(sb) { aac = parsed; } } }
                        info.aac = Some(aac);
                    }
                }
            }
            b"stts" if b.len() >= 8 => {
                let cnt = (be32(b, 4) as usize).min((b.len() - 8) / 8).min(MAX_MP4_SAMPLES);
                for i in 0..cnt { let o = 8 + i * 8; stts.push((be32(b, o), be32(b, o + 4))); }
            }
            b"stsc" if b.len() >= 8 => {
                let cnt = (be32(b, 4) as usize).min((b.len() - 8) / 12).min(MAX_MP4_SAMPLES);
                for i in 0..cnt { let o = 8 + i * 12; stsc.push((be32(b, o), be32(b, o + 4))); }
            }
            b"stsz" if b.len() >= 12 => {
                let (def_sz, raw_n) = (be32(b, 4), be32(b, 8) as usize);
                if def_sz != 0 {
                    let n = raw_n.min(MAX_MP4_SAMPLES);
                    stsz.resize(n, def_sz);
                } else {
                    let n = raw_n.min((b.len() - 12) / 4).min(MAX_MP4_SAMPLES);
                    for i in 0..n { let o = 12 + i * 4; stsz.push(be32(b, o)); }
                }
            }
            b"stco" if b.len() >= 8 => {
                let cnt = (be32(b, 4) as usize).min((b.len() - 8) / 4).min(MAX_MP4_SAMPLES);
                for i in 0..cnt { let o = 8 + i * 4; stco.push(be32(b, o) as u64); }
            }
            b"co64" if b.len() >= 8 => {
                let cnt = (be32(b, 4) as usize).min((b.len() - 8) / 8).min(MAX_MP4_SAMPLES);
                for i in 0..cnt { let o = 8 + i * 8; stco.push(be64(b, o)); }
            }
            b"stss" if b.len() >= 8 => {
                let cnt = (be32(b, 4) as usize).min((b.len() - 8) / 4).min(MAX_MP4_SAMPLES);
                for i in 0..cnt { let o = 8 + i * 4; stss.push(be32(b, o)); }
            }
            b"ctts" if b.len() >= 8 => {
                let cnt = (be32(b, 4) as usize).min((b.len() - 8) / 8).min(MAX_MP4_SAMPLES);
                for i in 0..cnt { let o = 8 + i * 8; ctts.push((be32(b, o), be32(b, o + 4) as i32)); }
            }
            _ => {}
        }
    }
    if stsz.is_empty() || stco.is_empty() || stsc.is_empty() { return; }
    let ts = info.timescale.max(1) as f64;
    let (mut dts_list, mut dur_list, mut cur_dts) = (Vec::with_capacity(stsz.len()), Vec::with_capacity(stsz.len()), 0u64);
    for (cnt, dur) in stts { for _ in 0..cnt { if dts_list.len() >= stsz.len() { break; } dts_list.push(cur_dts); dur_list.push(dur); cur_dts += dur as u64; } }
    let mut cts_list = vec![0i32; stsz.len()];
    let mut ci = 0usize;
    for (cnt, off) in ctts { for _ in 0..cnt { if ci >= cts_list.len() { break; } cts_list[ci] = off; ci += 1; } }
    let mut sample_idx = 0usize;
    for (chunk_idx, &chunk_off) in stco.iter().enumerate() {
        let chunk_num = (chunk_idx + 1) as u32;
        let mut samples_in_chunk = stsc[0].1;
        for &(first_c, spc) in &stsc { if first_c <= chunk_num { samples_in_chunk = spc; } else { break; } }
        let mut off = chunk_off;
        for _ in 0..samples_in_chunk {
            if sample_idx >= stsz.len() { break; }
            let sz = stsz[sample_idx];
            let dts = dts_list.get(sample_idx).copied().unwrap_or(0) as f64 / ts;
            let dur = dur_list.get(sample_idx).copied().unwrap_or(1000) as f64 / ts;
            let pts = (dts_list.get(sample_idx).copied().unwrap_or(0) as i64 + cts_list[sample_idx] as i64).max(0) as f64 / ts;
            let is_kf = stss.is_empty() || stss.binary_search(&((sample_idx + 1) as u32)).is_ok();
            info.samples.push(Mp4Sample { offset: off, size: sz, pts_secs: pts, dts_secs: dts, duration_secs: dur, is_keyframe: is_kf, is_video: false });
            off += sz as u64; sample_idx += 1;
        }
    }
}

fn parse_avcc(b: &[u8], width: u32, height: u32) -> Option<AvcConfig> {
    if b.len() < 7 { return None; }
    let nalu_length_size = ((b[4] & 0x03) + 1) as usize;
    let num_sps = (b[5] & 0x1F) as usize;
    let mut p = 6usize;
    let mut sps = Vec::new();
    for _ in 0..num_sps {
        if p + 2 > b.len() { break; }
        let len = be16(b, p) as usize; p += 2;
        if p + len > b.len() { break; }
        sps.push(b[p..p + len].to_vec()); p += len;
    }
    let mut pps = Vec::new();
    if p < b.len() {
        let num_pps = b[p] as usize; p += 1;
        for _ in 0..num_pps {
            if p + 2 > b.len() { break; }
            let len = be16(b, p) as usize; p += 2;
            if p + len > b.len() { break; }
            pps.push(b[p..p + len].to_vec()); p += len;
        }
    }
    Some(AvcConfig { width, height, nalu_length_size, sps, pps })
}

fn rate_to_index(rate: u32) -> u8 { AAC_RATES.iter().position(|&r| r == rate).unwrap_or(4) as u8 }

fn read_esds_len(b: &[u8], p: &mut usize) -> Option<usize> {
    let mut len = 0usize;
    for _ in 0..4 {
        if *p >= b.len() { return None; }
        let byte = b[*p];
        *p += 1;
        len = (len << 7) | (byte & 0x7F) as usize;
        if (byte & 0x80) == 0 { return Some(len); }
    }
    Some(len)
}

fn parse_esds_aac(b: &[u8]) -> Option<AacConfig> {
    if b.len() < 10 { return None; }
    let mut p = 4usize; // skip version + flags
    while p < b.len() {
        let tag = b[p];
        p += 1;
        let len = read_esds_len(b, &mut p)?;
        let end = (p + len).min(b.len());
        match tag {
            0x03 => {
                // ES_Descriptor: skip ES_ID (2) + flags (1) + optional fields
                if p + 3 > end { return None; }
                let flags = b[p + 2];
                p += 3;
                if (flags & 0x80) != 0 { p = (p + 2).min(end); }
                if (flags & 0x40) != 0 && p < end { let ulen = b[p] as usize; p = (p + 1 + ulen).min(end); }
                if (flags & 0x20) != 0 { p = (p + 2).min(end); }
            }
            0x04 => {
                // DecoderConfigDescriptor: skip 13-byte header then descend into child descriptors
                if p + 13 > end { return None; }
                p += 13;
            }
            0x05 => {
                if len >= 2 && p + 2 <= end {
                    let b0 = b[p];
                    let b1 = b[p + 1];
                    let obj = (b0 >> 3) & 0x1F;
                    let freq_idx = ((b0 & 0x07) << 1) | ((b1 >> 7) & 0x01);
                    let chan = (b1 >> 3) & 0x0F;
                    if (freq_idx as usize) < AAC_RATES.len() && chan > 0 {
                        return Some(AacConfig {
                            object_type: obj.max(2),
                            sample_rate_index: freq_idx,
                            sample_rate: AAC_RATES[freq_idx as usize],
                            channels: chan,
                        });
                    }
                }
                return None;
            }
            _ => { p = end; }
        }
    }
    None
}

/// Parses a single fMP4 segment (`moof` + `mdat`) and returns samples with byte offsets relative to `segment_bytes`.
pub fn parse_fragment(segment_bytes: &[u8], track: &Mp4TrackInfo) -> Vec<Mp4Sample> {
    let mut out = Vec::new();
    let ts = track.timescale.max(1) as f64;
    let boxes: Vec<([u8; 4], &[u8], u64)> = BoxIter::new(segment_bytes, 0).collect();

    for (bi, &(k, b, off)) in boxes.iter().enumerate() {
        if &k == b"moof" {
            let moof_start = off;
            let mut base_decode_time: u64 = 0;
            let mut def_dur = track.default_sample_duration;
            let mut def_sz = track.default_sample_size;
            let mut def_flags: u32 = 0;
            let mut base_data_offset: Option<u64> = None;
            let next_mdat_payload: u64 = boxes[bi + 1..]
                .iter()
                .find(|(mk, _, _)| mk == b"mdat")
                .map(|(_, _, moff)| {
                    let hdr = if (*moff as usize) + 4 <= segment_bytes.len() && be32(segment_bytes, *moff as usize) == 1 { 16u64 } else { 8u64 };
                    moff + hdr
                })
                .unwrap_or(0);

            for (tk, tb, _) in BoxIter::new(b, off + 8) {
                if &tk == b"traf" {
                    let mut trun_data_offset: Option<i32> = None;
                    for (ck, cb, _) in BoxIter::new(tb, 0) {
                        if &ck == b"tfhd" && cb.len() >= 8 {
                            let flags = be32(cb, 0) & 0x00FF_FFFF;
                            let mut p = 8usize;
                            if (flags & 0x01) != 0 && p + 8 <= cb.len() { base_data_offset = Some(be64(cb, p)); p += 8; }
                            if (flags & 0x02) != 0 {
                                if p + 4 <= cb.len() { p += 4; } else { p = cb.len(); }
                            }
                            if (flags & 0x08) != 0 && p + 4 <= cb.len() { def_dur = be32(cb, p); p += 4; }
                            if (flags & 0x10) != 0 && p + 4 <= cb.len() { def_sz = be32(cb, p); p += 4; }
                            if (flags & 0x20) != 0 && p + 4 <= cb.len() { def_flags = be32(cb, p); }
                        } else if &ck == b"tfdt" && cb.len() >= 8 {
                            let ver = cb[0];
                            base_decode_time = if ver == 1 && cb.len() >= 12 { be64(cb, 4) } else { be32(cb, 4) as u64 };
                        } else if &ck == b"trun" && cb.len() >= 8 {
                            let flags = be32(cb, 0) & 0x00FF_FFFF;
                            let raw_count = be32(cb, 4) as usize;
                            let mut p = 8usize;
                            if (flags & 0x01) != 0 && p + 4 <= cb.len() {
                                trun_data_offset = Some(be32(cb, p) as i32);
                                p += 4;
                            }
                            let mut first_flags = def_flags;
                            if (flags & 0x04) != 0 && p + 4 <= cb.len() {
                                first_flags = be32(cb, p);
                                p += 4;
                            }
                            let entry_bytes: usize =
                                (if (flags & 0x100) != 0 { 4 } else { 0 })
                                + (if (flags & 0x200) != 0 { 4 } else { 0 })
                                + (if (flags & 0x400) != 0 { 4 } else { 0 })
                                + (if (flags & 0x800) != 0 { 4 } else { 0 });
                            let max_by_bytes = if entry_bytes > 0 {
                                cb.len().saturating_sub(p) / entry_bytes
                            } else {
                                MAX_TRUN_SAMPLES
                            };
                            let count = raw_count.min(max_by_bytes).min(MAX_TRUN_SAMPLES);
                            let base_off = base_data_offset.unwrap_or(moof_start);
                            let mut cur_off = match trun_data_offset {
                                Some(rel) if rel >= 0 => match base_off.checked_add(rel as u64) {
                                    Some(v) => v,
                                    None => continue,
                                },
                                Some(rel) => base_off.saturating_sub(rel.unsigned_abs() as u64),
                                None => next_mdat_payload,
                            };
                            let mut cur_dts = base_decode_time;
                            for i in 0..count {
                                let dur = if (flags & 0x100) != 0 && p + 4 <= cb.len() { let v = be32(cb, p); p += 4; v } else { def_dur };
                                let sz = if (flags & 0x200) != 0 && p + 4 <= cb.len() { let v = be32(cb, p); p += 4; v } else { def_sz };
                                let sflags = if (flags & 0x400) != 0 && p + 4 <= cb.len() { let v = be32(cb, p); p += 4; v } else if i == 0 { first_flags } else { def_flags };
                                let cts = if (flags & 0x800) != 0 && p + 4 <= cb.len() { let v = be32(cb, p) as i32; p += 4; v } else { 0 };
                                let depends_on = (sflags >> 24) & 0x03;
                                let is_kf = if !track.is_video {
                                    true
                                } else if i == 0 || (flags & 0x400) != 0 || def_flags != 0 {
                                    (sflags & 0x0001_0000) == 0 && depends_on != 1
                                } else {
                                    false
                                };
                                let dts_s = cur_dts as f64 / ts;
                                let pts_ticks = if cts >= 0 {
                                    cur_dts.saturating_add(cts as u64)
                                } else {
                                    cur_dts.saturating_sub(cts.unsigned_abs() as u64)
                                };
                                let pts_s = pts_ticks as f64 / ts;
                                out.push(Mp4Sample {
                                    offset: cur_off,
                                    size: sz,
                                    pts_secs: pts_s,
                                    dts_secs: dts_s,
                                    duration_secs: dur as f64 / ts,
                                    is_keyframe: is_kf,
                                    is_video: track.is_video,
                                });
                                cur_off = match cur_off.checked_add(sz as u64) {
                                    Some(v) => v,
                                    None => break,
                                };
                                cur_dts = cur_dts.saturating_add(dur as u64);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn avcc_to_annexb(cfg: &AvcConfig, sample: &[u8], prepend_sps_pps: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(sample.len() + 64);
    if prepend_sps_pps {
        for s in &cfg.sps { out.extend_from_slice(&[0, 0, 0, 1]); out.extend_from_slice(s); }
        for p in &cfg.pps { out.extend_from_slice(&[0, 0, 0, 1]); out.extend_from_slice(p); }
    }
    let nlen = cfg.nalu_length_size.clamp(1, 4);
    let mut pos = 0usize;
    while pos + nlen <= sample.len() {
        let mut len = 0usize;
        for i in 0..nlen { len = (len << 8) | sample[pos + i] as usize; }
        pos += nlen;
        if len == 0 || pos + len > sample.len() { break; }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&sample[pos..pos + len]);
        pos += len;
    }
    out
}

pub fn wrap_adts(cfg: &AacConfig, raw_aac: &[u8]) -> Vec<u8> {
    let frame_len = raw_aac.len() + 7;
    let profile = cfg.object_type.saturating_sub(1) & 0x03;
    let freq_idx = cfg.sample_rate_index & 0x0F;
    let chan = cfg.channels & 0x07;
    let mut out = Vec::with_capacity(frame_len);
    out.push(0xFF); out.push(0xF1);
    out.push((profile << 6) | (freq_idx << 2) | ((chan >> 2) & 0x01));
    out.push(((chan & 0x03) << 6) | (((frame_len >> 11) & 0x03) as u8));
    out.push(((frame_len >> 3) & 0xFF) as u8);
    out.push((((frame_len & 0x07) << 5) as u8) | 0x1F);
    out.push(0xFC);
    out.extend_from_slice(raw_aac);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_avcc_to_annexb_and_adts() {
        let cfg = AvcConfig { width: 1920, height: 1080, nalu_length_size: 4, sps: vec![vec![0x67, 0x64]], pps: vec![vec![0x68, 0xEE]] };
        let sample = [0, 0, 0, 3, 0x65, 0x88, 0x84];
        let annexb = avcc_to_annexb(&cfg, &sample, true);
        assert_eq!(annexb, vec![0, 0, 0, 1, 0x67, 0x64, 0, 0, 0, 1, 0x68, 0xEE, 0, 0, 0, 1, 0x65, 0x88, 0x84]);
        let aac = AacConfig { object_type: 2, sample_rate_index: 4, sample_rate: 44100, channels: 2 };
        let adts = wrap_adts(&aac, &[0x21, 0x10, 0x04]);
        assert_eq!(adts.len(), 10);
        assert_eq!(adts[0], 0xFF);
        assert_eq!(adts[1], 0xF1);
    }
}


#[cfg(test)]
mod p0_mp4_tests {
    use super::*;

    #[test]
    fn tz011_box_iter_u64_max_no_panic() {
        let mut bad = Vec::new();
        // First valid 8-byte box so start=8 for the second box
        bad.extend_from_slice(&8u32.to_be_bytes());
        bad.extend_from_slice(b"free");
        // Second box with raw_size=1 and 64-bit size = u64::MAX (8 + u64::MAX overflows)
        bad.extend_from_slice(&1u32.to_be_bytes());
        bad.extend_from_slice(b"mdat");
        bad.extend_from_slice(&u64::MAX.to_be_bytes());
        assert_eq!(BoxIter::new(&bad, 0).count(), 1);
    }

    #[test]
    fn tz011_trun_huge_count_bounded() {
        let mut trun = Vec::new();
        trun.extend_from_slice(&0x0000_0200u32.to_be_bytes()); // sample_size_present
        trun.extend_from_slice(&u32::MAX.to_be_bytes()); // malicious huge count
        let mut traf = Vec::new();
        let trun_len = (8 + trun.len()) as u32;
        traf.extend_from_slice(&trun_len.to_be_bytes());
        traf.extend_from_slice(b"trun");
        traf.extend_from_slice(&trun);
        let mut moof = Vec::new();
        let traf_len = (8 + traf.len()) as u32;
        moof.extend_from_slice(&traf_len.to_be_bytes());
        moof.extend_from_slice(b"traf");
        moof.extend_from_slice(&traf);
        let mut buf = Vec::new();
        let moof_len = (8 + moof.len()) as u32;
        buf.extend_from_slice(&moof_len.to_be_bytes());
        buf.extend_from_slice(b"moof");
        buf.extend_from_slice(&moof);
        let track = Mp4TrackInfo { timescale: 1000, is_video: true, ..Mp4TrackInfo::default() };
        let samples = parse_fragment(&buf, &track);
        assert!(samples.is_empty());
    }
}
