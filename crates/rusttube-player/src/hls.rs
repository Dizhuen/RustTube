//! Pure-Rust HLS (.m3u8) playlist parser (MPEG-TS + fMP4 #EXT-X-MAP + #EXT-X-MEDIA audio)
//! and 188-byte MPEG-TS demuxer for YouTube Live streams.

#[derive(Debug, Clone)]
pub struct HlsVariant {
    pub bandwidth: u64,
    pub width: u32,
    pub height: u32,
    pub frame_rate: f64,
    pub audio_group: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct HlsAudioRendition {
    pub group_id: String,
    pub name: String,
    pub is_default: bool,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct HlsSegment {
    pub sequence: u64,
    pub duration_secs: f64,
    pub discontinuity: bool,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct HlsMediaPlaylist {
    pub target_duration: f64,
    pub media_sequence: u64,
    pub map_url: Option<String>,
    pub is_endlist: bool,
    pub segments: Vec<HlsSegment>,
}

#[derive(Debug, Clone)]
pub struct TsPacketOut {
    pub is_video: bool,
    pub pts_secs: f64,
    pub data: Vec<u8>,
}

pub fn resolve_url(base: &str, rel: &str) -> String {
    if rel.starts_with(concat!("http", "://")) || rel.starts_with(concat!("https", "://")) {
        return rel.to_string();
    }
    if rel.starts_with("//") {
        if let Some(pos) = base.find("://") {
            return format!("{}:{}", &base[..pos], rel);
        }
    }
    let base_no_query = base.split('?').next().unwrap_or(base);
    if rel.starts_with('/') {
        if let Some(pos) = base_no_query.find("://") {
            let after = &base_no_query[pos + 3..];
            if let Some(slash) = after.find('/') {
                return format!("{}{}", &base_no_query[..pos + 3 + slash], rel);
            }
            return format!("{}{}", base_no_query, rel);
        }
    }
    if let Some(slash) = base_no_query.rfind('/') {
        format!("{}{}", &base_no_query[..=slash], rel)
    } else {
        rel.to_string()
    }
}

fn split_attrs(attrs: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_q = false;
    let mut start = 0usize;
    for (idx, ch) in attrs.char_indices() {
        if ch == '"' {
            in_q = !in_q;
        } else if ch == ',' && !in_q {
            parts.push(&attrs[start..idx]);
            start = idx + 1;
        }
    }
    parts.push(&attrs[start..]);
    parts
}

fn unquote(s: &str) -> &str {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        &t[1..t.len() - 1]
    } else {
        t
    }
}

pub fn parse_audio_renditions(base_url: &str, m3u8: &str) -> Vec<HlsAudioRendition> {
    let mut out = Vec::new();
    for line in m3u8.lines() {
        let l = line.trim();
        if let Some(attrs) = l.strip_prefix("#EXT-X-MEDIA:") {
            let mut is_audio = false;
            let mut group_id = String::new();
            let mut name = String::new();
            let mut is_default = false;
            let mut uri = String::new();
            for part in split_attrs(attrs) {
                let p = part.trim();
                if let Some(v) = p.strip_prefix("TYPE=") {
                    is_audio = unquote(v).eq_ignore_ascii_case("AUDIO");
                } else if let Some(v) = p.strip_prefix("GROUP-ID=") {
                    group_id = unquote(v).to_string();
                } else if let Some(v) = p.strip_prefix("NAME=") {
                    name = unquote(v).to_string();
                } else if let Some(v) = p.strip_prefix("DEFAULT=") {
                    is_default = unquote(v).eq_ignore_ascii_case("YES");
                } else if let Some(v) = p.strip_prefix("URI=") {
                    uri = unquote(v).to_string();
                }
            }
            if is_audio && !uri.is_empty() {
                out.push(HlsAudioRendition {
                    group_id,
                    name,
                    is_default,
                    url: resolve_url(base_url, &uri),
                });
            }
        }
    }
    out
}

pub fn select_audio_rendition<'a>(
    renditions: &'a [HlsAudioRendition],
    group_id: Option<&str>,
) -> Option<&'a HlsAudioRendition> {
    if let Some(gid) = group_id {
        if let Some(r) = renditions.iter().find(|r| r.group_id == gid && r.is_default) {
            return Some(r);
        }
        if let Some(r) = renditions.iter().find(|r| r.group_id == gid) {
            return Some(r);
        }
    }
    renditions.iter().find(|r| r.is_default).or_else(|| renditions.first())
}

pub fn parse_master_playlist(base_url: &str, m3u8: &str) -> Vec<HlsVariant> {
    let mut out = Vec::new();
    let mut lines = m3u8.lines();
    while let Some(line) = lines.next() {
        let l = line.trim();
        if let Some(attrs) = l.strip_prefix("#EXT-X-STREAM-INF:") {
            let (mut bw, mut w, mut h) = (0u64, 0u32, 0u32);
            let mut fps = 30.0f64;
            let mut audio_group: Option<String> = None;
            for part in split_attrs(attrs) {
                let p = part.trim();
                if let Some(v) = p.strip_prefix("BANDWIDTH=") {
                    bw = v.trim().parse().unwrap_or(0);
                } else if let Some(v) = p.strip_prefix("RESOLUTION=") {
                    let mut wh = v.trim().split('x');
                    w = wh.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                    h = wh.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                } else if let Some(v) = p.strip_prefix("FRAME-RATE=") {
                    fps = v.trim().parse().unwrap_or(30.0);
                } else if let Some(v) = p.strip_prefix("AUDIO=") {
                    let g = unquote(v);
                    if !g.is_empty() {
                        audio_group = Some(g.to_string());
                    }
                }
            }
            for next in lines.by_ref() {
                let nl = next.trim();
                if !nl.is_empty() && !nl.starts_with('#') {
                    out.push(HlsVariant {
                        bandwidth: bw,
                        width: w,
                        height: h,
                        frame_rate: fps,
                        audio_group,
                        url: resolve_url(base_url, nl),
                    });
                    break;
                }
            }
        }
    }
    out
}

pub fn select_best_variant(variants: &[HlsVariant], max_height: u32) -> Option<&HlsVariant> {
    variants
        .iter()
        .filter(|v| max_height == 0 || v.height == 0 || v.height <= max_height)
        .max_by_key(|v| (v.height as u64) * 10_000_000 + v.bandwidth)
        .or_else(|| variants.first())
}

const MAX_HLS_SEGMENTS: usize = 4096;
const MAX_PES_FRAME_BYTES: usize = 4 * 1024 * 1024;

pub fn parse_media_playlist_full(base_url: &str, m3u8: &str) -> HlsMediaPlaylist {
    let mut target_duration = 2.0f64;
    let mut media_sequence = 0u64;
    let mut map_url: Option<String> = None;
    let mut is_endlist = false;
    let mut segments = Vec::new();
    let mut next_dur = 2.0f64;
    let mut next_disc = false;
    let mut seq_idx = 0u64;

    for line in m3u8.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("#EXT-X-TARGETDURATION:") {
            if let Ok(d) = rest.trim().parse::<f64>() {
                if d.is_finite() && d > 0.0 {
                    target_duration = d;
                }
            }
        } else if let Some(rest) = l.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            media_sequence = rest.trim().parse().unwrap_or(0);
        } else if let Some(attrs) = l.strip_prefix("#EXT-X-MAP:") {
            for part in split_attrs(attrs) {
                if let Some(v) = part.trim().strip_prefix("URI=") {
                    let u = unquote(v);
                    if !u.is_empty() {
                        map_url = Some(resolve_url(base_url, u));
                    }
                }
            }
        } else if l == "#EXT-X-DISCONTINUITY" {
            next_disc = true;
        } else if l == "#EXT-X-ENDLIST" {
            is_endlist = true;
        } else if let Some(rest) = l.strip_prefix("#EXTINF:") {
            if let Ok(d) = rest.split(',').next().unwrap_or("2.0").trim().parse::<f64>() {
                next_dur = if d.is_finite() && d > 0.0 { d } else { 2.0 };
            }
        } else if !l.is_empty() && !l.starts_with('#') {
            if segments.len() >= MAX_HLS_SEGMENTS {
                break;
            }
            let safe_dur = if next_dur.is_finite() && next_dur > 0.0 { next_dur } else { 2.0 };
            segments.push(HlsSegment {
                sequence: media_sequence.saturating_add(seq_idx),
                duration_secs: safe_dur,
                discontinuity: next_disc,
                url: resolve_url(base_url, l),
            });
            seq_idx += 1;
            next_disc = false;
        }
    }

    HlsMediaPlaylist {
        target_duration,
        media_sequence,
        map_url,
        is_endlist,
        segments,
    }
}

pub fn parse_media_playlist(base_url: &str, m3u8: &str) -> Vec<HlsSegment> {
    parse_media_playlist_full(base_url, m3u8).segments
}


pub const MPEGTS_PTS_WRAP_SECS: f64 = 8_589_934_592.0 / 90_000.0;

#[derive(Debug, Clone, Default)]
pub struct PtsRebaser {
    base_pts: Option<f64>,
    wrap_offset: f64,
    discontinuity_offset: f64,
    last_raw_pts: Option<f64>,
    last_out_pts: f64,
    pending_discontinuity: bool,
}

impl PtsRebaser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_discontinuity(&mut self) {
        if self.base_pts.is_some() {
            self.pending_discontinuity = true;
        }
    }

    pub fn rebase(&mut self, raw_pts: f64) -> f64 {
        if !raw_pts.is_finite() || raw_pts < 0.0 {
            return self.last_out_pts;
        }
        if self.base_pts.is_none() {
            self.base_pts = Some(raw_pts);
            self.last_raw_pts = Some(raw_pts);
            self.last_out_pts = 0.0;
            self.pending_discontinuity = false;
            return 0.0;
        }
        if self.pending_discontinuity {
            let next_base = self.last_out_pts + 0.033;
            self.base_pts = Some(raw_pts);
            self.wrap_offset = 0.0;
            self.discontinuity_offset = next_base;
            self.last_raw_pts = Some(raw_pts);
            self.last_out_pts = next_base;
            self.pending_discontinuity = false;
            return next_base;
        }
        let half_wrap = MPEGTS_PTS_WRAP_SECS * 0.5;
        let mut effective_wrap = self.wrap_offset;
        if let Some(prev) = self.last_raw_pts {
            if prev > raw_pts + half_wrap {
                self.wrap_offset += MPEGTS_PTS_WRAP_SECS;
                effective_wrap = self.wrap_offset;
                self.last_raw_pts = Some(raw_pts);
            } else if raw_pts > prev + half_wrap && self.wrap_offset >= MPEGTS_PTS_WRAP_SECS {
                effective_wrap = self.wrap_offset - MPEGTS_PTS_WRAP_SECS;
            } else if raw_pts > prev {
                self.last_raw_pts = Some(raw_pts);
            }
        } else {
            self.last_raw_pts = Some(raw_pts);
        }
        let base = self.base_pts.unwrap_or(0.0);
        let mut out = (raw_pts + effective_wrap - base) + self.discontinuity_offset;
        if !out.is_finite() || out < 0.0 {
            out = 0.0;
        }
        if out > self.last_out_pts {
            self.last_out_pts = out;
        }
        out
    }
}

pub fn demux_mpegts(ts: &[u8]) -> Vec<TsPacketOut> {
    let (mut pmt_pid, mut video_pid, mut audio_pid): (Option<u16>, Option<u16>, Option<u16>) =
        (None, None, None);
    let (mut cur_video, mut cur_video_pts) = (Vec::new(), 0.0f64);
    let (mut cur_audio, mut cur_audio_pts) = (Vec::new(), 0.0f64);
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 188 <= ts.len() {
        if ts[pos] != 0x47 {
            pos += 1;
            continue;
        }
        let pkt = &ts[pos..pos + 188];
        pos += 188;
        let pusi = (pkt[1] & 0x40) != 0;
        let pid = (((pkt[1] & 0x1F) as u16) << 8) | pkt[2] as u16;
        let afc = (pkt[3] >> 4) & 0x03;
        if (afc & 0x01) == 0 {
            continue;
        }
        let mut off = 4usize;
        if (afc & 0x02) != 0 {
            off += 1 + pkt[4] as usize;
        }
        if off >= 188 {
            continue;
        }
        let payload = &pkt[off..];
        if pid == 0 && pusi {
            let ptr = payload[0] as usize;
            if 1 + ptr >= payload.len() {
                continue;
            }
            let sec = &payload[1 + ptr..];
            if sec.len() >= 12 {
                let sec_len = ((((sec[1] & 0x0F) as usize) << 8) | sec[2] as usize)
                    .min(sec.len().saturating_sub(3));
                let end = (3 + sec_len).saturating_sub(4).min(sec.len());
                let mut off_pat = 8usize;
                while off_pat + 4 <= end {
                    let program_number = ((sec[off_pat] as u16) << 8) | sec[off_pat + 1] as u16;
                    let candidate_pid =
                        (((sec[off_pat + 2] & 0x1F) as u16) << 8) | sec[off_pat + 3] as u16;
                    if program_number != 0 {
                        pmt_pid = Some(candidate_pid);
                        break;
                    }
                    off_pat += 4;
                }
            }
        } else if Some(pid) == pmt_pid && pusi {
            let ptr = payload[0] as usize;
            if 1 + ptr >= payload.len() {
                continue;
            }
            let sec = &payload[1 + ptr..];
            if sec.len() >= 12 {
                let sec_len =
                    ((((sec[1] & 0x0F) as usize) << 8) | sec[2] as usize).min(sec.len().saturating_sub(3));
                let prog_info_len = (((sec[10] & 0x0F) as usize) << 8) | sec[11] as usize;
                let mut i = 12 + prog_info_len;
                let end = (3 + sec_len).saturating_sub(4).min(sec.len());
                while i + 5 <= end {
                    let stype = sec[i];
                    let epid = (((sec[i + 1] & 0x1F) as u16) << 8) | sec[i + 2] as u16;
                    let es_len = (((sec[i + 3] & 0x0F) as usize) << 8) | sec[i + 4] as usize;
                    if stype == 0x1B && video_pid.is_none() {
                        video_pid = Some(epid);
                    }
                    if stype == 0x0F && audio_pid.is_none() {
                        audio_pid = Some(epid);
                    }
                    i += 5 + es_len;
                }
            }
        } else if Some(pid) == video_pid {
            if pusi {
                if !cur_video.is_empty() {
                    out.push(TsPacketOut {
                        is_video: true,
                        pts_secs: cur_video_pts,
                        data: std::mem::take(&mut cur_video),
                    });
                }
                let (pts, hdr_len) = parse_pes_header(payload);
                if let Some(p) = pts {
                    cur_video_pts = p;
                }
                if hdr_len < payload.len() {
                    cur_video.extend_from_slice(&payload[hdr_len..]);
                }
            } else if !cur_video.is_empty() {
                if cur_video.len().saturating_add(payload.len()) > MAX_PES_FRAME_BYTES {
                    cur_video.clear();
                } else {
                    cur_video.extend_from_slice(payload);
                }
            }
        } else if Some(pid) == audio_pid {
            if pusi {
                if !cur_audio.is_empty() {
                    out.push(TsPacketOut {
                        is_video: false,
                        pts_secs: cur_audio_pts,
                        data: std::mem::take(&mut cur_audio),
                    });
                }
                let (pts, hdr_len) = parse_pes_header(payload);
                if let Some(p) = pts {
                    cur_audio_pts = p;
                }
                if hdr_len < payload.len() {
                    cur_audio.extend_from_slice(&payload[hdr_len..]);
                }
            } else if !cur_audio.is_empty() {
                if cur_audio.len().saturating_add(payload.len()) > MAX_PES_FRAME_BYTES {
                    cur_audio.clear();
                } else {
                    cur_audio.extend_from_slice(payload);
                }
            }
        }
    }
    if !cur_video.is_empty() {
        out.push(TsPacketOut {
            is_video: true,
            pts_secs: cur_video_pts,
            data: cur_video,
        });
    }
    if !cur_audio.is_empty() {
        out.push(TsPacketOut {
            is_video: false,
            pts_secs: cur_audio_pts,
            data: cur_audio,
        });
    }
    out
}

fn parse_pes_header(p: &[u8]) -> (Option<f64>, usize) {
    if p.len() < 9 || p[0] != 0 || p[1] != 0 || p[2] != 1 {
        return (None, 0);
    }
    let flags = p[7];
    let hdr_data_len = p[8] as usize;
    let pts = if (flags & 0x80) != 0 && p.len() >= 14 {
        let p0 = ((p[9] as u64 >> 1) & 0x07) << 30;
        let p1 = (p[10] as u64) << 22;
        let p2 = ((p[11] as u64 >> 1) & 0x7F) << 15;
        let p3 = (p[12] as u64) << 7;
        let p4 = (p[13] as u64 >> 1) & 0x7F;
        Some((p0 | p1 | p2 | p3 | p4) as f64 / 90_000.0)
    } else {
        None
    };
    (pts, (9 + hdr_data_len).min(p.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_hls_master_and_media_parse() {
        let master = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a1\",NAME=\"Original\",DEFAULT=YES,URI=\"audio.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720,FRAME-RATE=60.000,AUDIO=\"a1\"\n720.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080,FRAME-RATE=30.000,AUDIO=\"a1\"\n1080.m3u8\n";
        let base = concat!("https", "://cdn.example/live/master.m3u8?token=abc");
        let vars = parse_master_playlist(base, master);
        assert_eq!(vars.len(), 2);
        assert_eq!(vars[0].frame_rate, 60.0);
        assert_eq!(vars[0].audio_group.as_deref(), Some("a1"));
        let best = select_best_variant(&vars, 1080).unwrap();
        assert_eq!(best.url, concat!("https", "://cdn.example/live/1080.m3u8"));
        let auds = parse_audio_renditions(base, master);
        assert_eq!(auds.len(), 1);
        assert_eq!(
            select_audio_rendition(&auds, best.audio_group.as_deref()).unwrap().url,
            concat!("https", "://cdn.example/live/audio.m3u8")
        );
        let media = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:100\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:2.0,\nseg1.m4s\n#EXT-X-DISCONTINUITY\n#EXTINF:2.0,\nseg2.m4s\n#EXT-X-ENDLIST\n";
        let pl = parse_media_playlist_full(&best.url, media);
        assert_eq!(pl.target_duration, 4.0);
        assert_eq!(pl.media_sequence, 100);
        assert_eq!(pl.map_url.as_deref(), Some(concat!("https", "://cdn.example/live/init.mp4")));
        assert!(pl.is_endlist);
        assert_eq!(pl.segments.len(), 2);
        assert_eq!(pl.segments[0].sequence, 100);
        assert_eq!(pl.segments[1].sequence, 101);
        assert!(pl.segments[1].discontinuity);
    }
}


#[cfg(test)]
mod p0_hls_tests {
    use super::*;

    #[test]
    fn tz031_hls_segment_cap_and_nan_duration() {
        let mut m3u8 = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:NaN\n");
        for i in 0..4200 {
            m3u8.push_str("#EXTINF:-5.0,\n");
            m3u8.push_str(&format!("seg_{}.ts\n", i));
        }
        let pl = parse_media_playlist_full("https://example.com/live.m3u8", &m3u8);
        assert_eq!(pl.segments.len(), 4096);
        assert!(pl.target_duration.is_finite() && pl.target_duration > 0.0);
        assert!(pl.segments[0].duration_secs.is_finite() && pl.segments[0].duration_secs > 0.0);
    }
}

#[cfg(test)]
mod p1b_hls_tests {
    use super::*;

    fn make_ts_packet(pid: u16, pusi: bool, payload: &[u8]) -> [u8; 188] {
        let mut pkt = [0xFFu8; 188];
        pkt[0] = 0x47;
        pkt[1] = (if pusi { 0x40 } else { 0x00 }) | ((pid >> 8) as u8 & 0x1F);
        pkt[2] = (pid & 0xFF) as u8;
        pkt[3] = 0x10; // payload only
        let copy_len = payload.len().min(184);
        pkt[4..4 + copy_len].copy_from_slice(&payload[..copy_len]);
        pkt
    }

    fn encode_pts_pes(stream_id: u8, pts_90k: u64, body: &[u8]) -> Vec<u8> {
        let mut pes = vec![0x00, 0x00, 0x01, stream_id, 0x00, 0x00, 0x80, 0x80, 0x05];
        let b0 = 0x21 | ((((pts_90k >> 30) & 0x07) as u8) << 1);
        let b1 = ((pts_90k >> 22) & 0xFF) as u8;
        let b2 = 0x01 | ((((pts_90k >> 15) & 0x7F) as u8) << 1);
        let b3 = ((pts_90k >> 7) & 0xFF) as u8;
        let b4 = 0x01 | (((pts_90k & 0x7F) as u8) << 1);
        pes.extend_from_slice(&[b0, b1, b2, b3, b4]);
        pes.extend_from_slice(body);
        pes
    }

    #[test]
    fn test_demux_mpegts_pat_skips_nit_and_ignores_latm_audio() {
        let mut ts = Vec::new();
        // PAT: pointer=0, table_id=0, section_length=17 (5 header + 8 entries + 4 CRC)
        // Entry 0: program_number=0x0000 (NIT), pid=0x0010
        // Entry 1: program_number=0x0001 (real program), pmt_pid=0x0100
        let pat_payload = [
            0x00, // pointer field
            0x00, // table_id
            0xB0, 17, // section_syntax + section_length=17
            0x00, 0x01, 0xC1, 0x00, 0x00, // ts_id, ver, sec_num, last_sec
            0x00, 0x00, 0xE0, 0x10, // NIT (program 0, pid 0x0010)
            0x00, 0x01, 0xE1, 0x00, // Program 1 (pmt_pid 0x0100)
            0x00, 0x00, 0x00, 0x00, // CRC placeholder
        ];
        ts.extend_from_slice(&make_ts_packet(0x0000, true, &pat_payload));

        // PMT on PID 0x0100: H.264 (0x1B, pid 0x0101), LATM (0x11, pid 0x0102), ADTS (0x0F, pid 0x0103)
        // section_length = 9 (fixed after len) + 15 (3 ES * 5 bytes) + 4 (CRC) = 28
        let pmt_payload = [
            0x00, // pointer field
            0x02, // table_id = PMT
            0xB0, 28,
            0x00, 0x01, 0xC1, 0x00, 0x00,
            0xE1, 0x01, // PCR PID
            0xF0, 0x00, // program_info_length = 0
            0x1B, 0xE1, 0x01, 0xF0, 0x00, // H.264 -> 0x0101
            0x11, 0xE1, 0x02, 0xF0, 0x00, // LATM -> 0x0102 (must be ignored!)
            0x0F, 0xE1, 0x03, 0xF0, 0x00, // ADTS -> 0x0103 (must be selected!)
            0x00, 0x00, 0x00, 0x00, // CRC
        ];
        ts.extend_from_slice(&make_ts_packet(0x0100, true, &pmt_payload));

        let v_pes = encode_pts_pes(0xE0, 90_000, &[0x00, 0x00, 0x00, 0x01, 0x65, 0xAA]);
        let latm_pes = encode_pts_pes(0xC0, 90_000, &[0x56, 0xE0, 0x00, 0xBB]);
        let adts_pes = encode_pts_pes(0xC0, 90_000, &[0xFF, 0xF1, 0x50, 0x80]);

        ts.extend_from_slice(&make_ts_packet(0x0101, true, &v_pes));
        ts.extend_from_slice(&make_ts_packet(0x0102, true, &latm_pes));
        ts.extend_from_slice(&make_ts_packet(0x0103, true, &adts_pes));

        let pkts = demux_mpegts(&ts);
        assert_eq!(pkts.len(), 2, "expected 1 video + 1 ADTS audio packet, ignoring LATM");
        assert!(pkts[0].is_video);
        assert_eq!(&pkts[0].data[..6], &[0x00, 0x00, 0x00, 0x01, 0x65, 0xAA]);
        assert!(!pkts[1].is_video);
        assert_eq!(&pkts[1].data[..4], &[0xFF, 0xF1, 0x50, 0x80]);
    }

    #[test]
    fn test_pts_rebaser_normalizes_large_pts_and_33bit_wrap() {
        let mut rb = PtsRebaser::new();
        let p0 = rb.rebase(45_000.0);
        assert!((p0 - 0.0).abs() < 1e-6, "first PTS must rebase to 0.0, got {}", p0);

        let p1 = rb.rebase(95_443.7);
        assert!((p1 - 50_443.7).abs() < 1e-3, "expected ~50443.7, got {}", p1);

        // 33-bit wrap: 95443.7 -> 0.5
        let p2 = rb.rebase(0.5);
        assert!(p2 > p1, "PTS after 33-bit wrap must stay monotonic: p1={}, p2={}", p1, p2);
        let expected_p2 = 0.5 + MPEGTS_PTS_WRAP_SECS - 45_000.0;
        assert!((p2 - expected_p2).abs() < 1e-3, "expected {}, got {}", expected_p2, p2);

        // Discontinuity keeps monotonicity
        rb.on_discontinuity();
        let p3 = rb.rebase(10.0);
        assert!(p3 > p2, "PTS after discontinuity must stay monotonic: p2={}, p3={}", p2, p3);
        let p4 = rb.rebase(11.5);
        assert!((p4 - (p3 + 1.5)).abs() < 1e-6);
    }
}
