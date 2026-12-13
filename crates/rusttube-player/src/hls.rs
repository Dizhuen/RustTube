//! Pure-Rust HLS (.m3u8) playlist parser and 188-byte MPEG-TS demuxer for YouTube Live streams.

#[derive(Debug, Clone)]
pub struct HlsVariant { pub bandwidth: u64, pub width: u32, pub height: u32, pub url: String }
#[derive(Debug, Clone)]
pub struct HlsSegment { pub duration_secs: f64, pub url: String }
#[derive(Debug, Clone)]
pub struct TsPacketOut { pub is_video: bool, pub pts_secs: f64, pub data: Vec<u8> }

pub fn resolve_url(base: &str, rel: &str) -> String {
    if rel.starts_with(concat!("http", "://")) || rel.starts_with(concat!("https", "://")) { return rel.to_string(); }
    if rel.starts_with('/') {
        if let Some(pos) = base.find("://") {
            let after = &base[pos + 3..];
            if let Some(slash) = after.find('/') { return format!("{}{}", &base[..pos + 3 + slash], rel); }
        }
    }
    if let Some(slash) = base.rfind('/') { format!("{}{}", &base[..=slash], rel) } else { rel.to_string() }
}

pub fn parse_master_playlist(base_url: &str, m3u8: &str) -> Vec<HlsVariant> {
    let mut out = Vec::new();
    let mut lines = m3u8.lines();
    while let Some(line) = lines.next() {
        let l = line.trim();
        if let Some(attrs) = l.strip_prefix("#EXT-X-STREAM-INF:") {
            let (mut bw, mut w, mut h) = (0u64, 0u32, 0u32);
            let mut parts = Vec::new();
            let mut in_q = false;
            let mut start = 0usize;
            for (idx, ch) in attrs.char_indices() {
                if ch == '"' { in_q = !in_q; }
                else if ch == ',' && !in_q {
                    parts.push(&attrs[start..idx]);
                    start = idx + 1;
                }
            }
            parts.push(&attrs[start..]);
            for part in parts {
                if let Some(v) = part.trim().strip_prefix("BANDWIDTH=") { bw = v.parse().unwrap_or(0); }
                else if let Some(v) = part.trim().strip_prefix("RESOLUTION=") {
                    let mut wh = v.split('x');
                    w = wh.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                    h = wh.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                }
            }
            for next in lines.by_ref() {
                let nl = next.trim();
                if !nl.is_empty() && !nl.starts_with('#') {
                    out.push(HlsVariant { bandwidth: bw, width: w, height: h, url: resolve_url(base_url, nl) });
                    break;
                }
            }
        }
    }
    out
}

pub fn select_best_variant(variants: &[HlsVariant], max_height: u32) -> Option<&HlsVariant> {
    variants.iter()
        .filter(|v| max_height == 0 || v.height == 0 || v.height <= max_height)
        .max_by_key(|v| (v.height as u64) * 10_000_000 + v.bandwidth)
        .or_else(|| variants.first())
}

pub fn parse_media_playlist(base_url: &str, m3u8: &str) -> Vec<HlsSegment> {
    let mut out = Vec::new();
    let mut next_dur = 2.0f64;
    for line in m3u8.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("#EXTINF:") {
            next_dur = rest.split(',').next().unwrap_or("2.0").trim().parse().unwrap_or(2.0);
        } else if !l.is_empty() && !l.starts_with('#') {
            out.push(HlsSegment { duration_secs: next_dur, url: resolve_url(base_url, l) });
        }
    }
    out
}

pub fn demux_mpegts(ts: &[u8]) -> Vec<TsPacketOut> {
    let (mut pmt_pid, mut video_pid, mut audio_pid): (Option<u16>, Option<u16>, Option<u16>) = (None, None, None);
    let (mut cur_video, mut cur_video_pts) = (Vec::new(), 0.0f64);
    let (mut cur_audio, mut cur_audio_pts) = (Vec::new(), 0.0f64);
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 188 <= ts.len() {
        if ts[pos] != 0x47 { pos += 1; continue; }
        let pkt = &ts[pos..pos + 188];
        pos += 188;
        let pusi = (pkt[1] & 0x40) != 0;
        let pid = (((pkt[1] & 0x1F) as u16) << 8) | pkt[2] as u16;
        let afc = (pkt[3] >> 4) & 0x03;
        if (afc & 0x01) == 0 { continue; }
        let mut off = 4usize;
        if (afc & 0x02) != 0 { off += 1 + pkt[4] as usize; }
        if off >= 188 { continue; }
        let payload = &pkt[off..];
        if pid == 0 && pusi {
            let ptr = payload[0] as usize;
            if 1 + ptr >= payload.len() { continue; }
            let sec = &payload[1 + ptr..];
            if sec.len() >= 12 { pmt_pid = Some((((sec[10] & 0x1F) as u16) << 8) | sec[11] as u16); }
        } else if Some(pid) == pmt_pid && pusi {
            let ptr = payload[0] as usize;
            if 1 + ptr >= payload.len() { continue; }
            let sec = &payload[1 + ptr..];
            if sec.len() >= 12 {
                let sec_len = ((((sec[1] & 0x0F) as usize) << 8) | sec[2] as usize).min(sec.len().saturating_sub(3));
                let prog_info_len = (((sec[10] & 0x0F) as usize) << 8) | sec[11] as usize;
                let mut i = 12 + prog_info_len;
                let end = (3 + sec_len).saturating_sub(4).min(sec.len());
                while i + 5 <= end {
                    let stype = sec[i];
                    let epid = (((sec[i + 1] & 0x1F) as u16) << 8) | sec[i + 2] as u16;
                    let es_len = (((sec[i + 3] & 0x0F) as usize) << 8) | sec[i + 4] as usize;
                    if stype == 0x1B && video_pid.is_none() { video_pid = Some(epid); }
                    if (stype == 0x0F || stype == 0x11) && audio_pid.is_none() { audio_pid = Some(epid); }
                    i += 5 + es_len;
                }
            }
        } else if Some(pid) == video_pid {
            if pusi {
                if !cur_video.is_empty() { out.push(TsPacketOut { is_video: true, pts_secs: cur_video_pts, data: std::mem::take(&mut cur_video) }); }
                let (pts, hdr_len) = parse_pes_header(payload);
                if let Some(p) = pts { cur_video_pts = p; }
                if hdr_len < payload.len() { cur_video.extend_from_slice(&payload[hdr_len..]); }
            } else if !cur_video.is_empty() { cur_video.extend_from_slice(payload); }
        } else if Some(pid) == audio_pid {
            if pusi {
                if !cur_audio.is_empty() { out.push(TsPacketOut { is_video: false, pts_secs: cur_audio_pts, data: std::mem::take(&mut cur_audio) }); }
                let (pts, hdr_len) = parse_pes_header(payload);
                if let Some(p) = pts { cur_audio_pts = p; }
                if hdr_len < payload.len() { cur_audio.extend_from_slice(&payload[hdr_len..]); }
            } else if !cur_audio.is_empty() { cur_audio.extend_from_slice(payload); }
        }
    }
    if !cur_video.is_empty() { out.push(TsPacketOut { is_video: true, pts_secs: cur_video_pts, data: cur_video }); }
    if !cur_audio.is_empty() { out.push(TsPacketOut { is_video: false, pts_secs: cur_audio_pts, data: cur_audio }); }
    out
}

fn parse_pes_header(p: &[u8]) -> (Option<f64>, usize) {
    if p.len() < 9 || p[0] != 0 || p[1] != 0 || p[2] != 1 { return (None, 0); }
    let flags = p[7];
    let hdr_data_len = p[8] as usize;
    let pts = if (flags & 0x80) != 0 && p.len() >= 14 {
        let p0 = ((p[9] as u64 >> 1) & 0x07) << 30;
        let p1 = (p[10] as u64) << 22;
        let p2 = ((p[11] as u64 >> 1) & 0x7F) << 15;
        let p3 = (p[12] as u64) << 7;
        let p4 = (p[13] as u64 >> 1) & 0x7F;
        Some((p0 | p1 | p2 | p3 | p4) as f64 / 90_000.0)
    } else { None };
    (pts, (9 + hdr_data_len).min(p.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_hls_master_and_media_parse() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720\n720.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080\n1080.m3u8\n";
        let base = concat!("https", "://cdn.example/live/master.m3u8");
        let vars = parse_master_playlist(base, master);
        assert_eq!(vars.len(), 2);
        let best = select_best_variant(&vars, 1080).unwrap();
        assert_eq!(best.url, concat!("https", "://cdn.example/live/1080.m3u8"));
        let media = "#EXTM3U\n#EXTINF:2.0,\nseg1.ts\n#EXTINF:2.0,\nseg2.ts\n";
        let segs = parse_media_playlist(&best.url, media);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].url, concat!("https", "://cdn.example/live/seg1.ts"));
    }
}
