//! `rusttube-core`: Shared domain models, configuration, localization,
//! zero-dependency JSON, SHA-256, bounded LRU cache, and HTTP abstraction.

pub mod cache;
pub mod config;
pub mod error;
pub mod http;
pub mod i18n;
pub mod jpeg;
pub mod json;
pub mod logger;
pub mod models;
pub mod sha256;

pub use error::{Error, Result};
pub mod storage;


#[cfg(test)]
mod p0_audit_tests {
    use crate::cache::ByteBoundedLru;
    use crate::config::{finite_clamp, AppConfig};
    use crate::http::{sanitize_url_for_log, validate_http_header};
    use crate::jpeg::{decode_jpeg_rgba, decode_png_rgba};
    use crate::json::JsonValue;
    use crate::models::{AuthTokens, StoryboardLevel, StoryboardSpec};
    use crate::storage::atomic_write_private;

    #[test]
    fn tz005_sanitize_url_utf8_no_panic() {
        let url = format!("https://example.com/{}?token=secret", "ж".repeat(80));
        let sanitized = sanitize_url_for_log(&url);
        assert!(sanitized.ends_with("..."));
        assert!(!sanitized.contains("token=secret"));
    }

    #[test]
    fn tz010_validate_http_header_rejects_crlf() {
        assert!(validate_http_header("X-Test", "ok").is_ok());
        assert!(validate_http_header("X-Test", "a\r\nEvil: b").is_err());
        assert!(validate_http_header("Bad\nName", "v").is_err());
        assert!(validate_http_header("X-Test", "a\0b").is_err());
    }

    #[test]
    fn tz012_jpeg_sof2_oversized_and_bad_sampling_rejected() {
        // Minimal SOI + SOF2 with 8192x8192
        let bad_size = [
            0xFF, 0xD8, 0xFF, 0xC2, 0x00, 0x0B, 0x08, 0x20, 0x00, 0x20, 0x00, 0x01, 0x01, 0x11, 0x00,
        ];
        assert!(decode_jpeg_rgba(&bad_size).is_none());
        // Minimal SOI + SOF0 with 16x16 and h_samp = 15
        let bad_samp = [
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x10, 0x00, 0x10, 0x01, 0x01, 0xF1, 0x00,
        ];
        assert!(decode_jpeg_rgba(&bad_samp).is_none());
    }

    #[test]
    fn tz013_png_overflow_len_and_oversized_rejected() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&0xFFFF_FFF8u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&[0u8; 32]);
        assert!(decode_png_rgba(&png).is_none());

        // Valid IHDR with 4096x4096 -> rejected by 2048 cap
        let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
        big.extend_from_slice(&13u32.to_be_bytes());
        big.extend_from_slice(b"IHDR");
        big.extend_from_slice(&4096u32.to_be_bytes());
        big.extend_from_slice(&4096u32.to_be_bytes());
        big.extend_from_slice(&[8, 6, 0, 0, 0]);
        big.extend_from_slice(&[0u8; 4]); // CRC
        assert!(decode_png_rgba(&big).is_none());
    }

    #[test]
    fn tz016_atomic_write_private_mode_0600() {
        let p = std::env::temp_dir().join(format!("rt_tz016_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        atomic_write_private(&p, b"{\"ok\":true}").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"ok\":true}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn tz017_auth_tokens_debug_redacted() {
        let t = AuthTokens {
            access_token: "ya29.super_secret_access".into(),
            refresh_token: Some("1//super_secret_refresh".into()),
            expires_at_unix: 12345,
            account_name: Some("Tester".into()),
            account_handle: None,
            account_avatar_url: None,
        };
        let dbg = format!("{:?}", t);
        assert!(!dbg.contains("super_secret_access"));
        assert!(!dbg.contains("super_secret_refresh"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn tz021_storyboard_zero_cols_and_nan_safe() {
        let spec = StoryboardSpec {
            levels: vec![StoryboardLevel {
                level_index: 0,
                url_template: "https://i.ytimg.com/sb/x/$L/$N.jpg".into(),
                frame_width: 160,
                frame_height: 90,
                frame_count: 100,
                cols: 0,
                rows: 5,
                interval_ms: 2000,
                name: "M$M".into(),
                sigh: "abc".into(),
            }],
        };
        assert!(spec.frame_at(10.0, 100.0).is_none());
        let spec_ok = StoryboardSpec {
            levels: vec![StoryboardLevel {
                cols: 5,
                rows: 5,
                ..spec.levels[0].clone()
            }],
        };
        assert!(spec_ok.frame_at(f64::NAN, 100.0).is_none());
        assert!(spec_ok.frame_at(10.0, f64::INFINITY).is_none());
    }

    #[test]
    fn tz022_lru_oversized_item_preserves_cache() {
        let mut lru: ByteBoundedLru<String, u32> = ByteBoundedLru::new(1024);
        lru.insert_with_keys("a".into(), 1, 400);
        lru.insert_with_keys("b".into(), 2, 400);
        let evicted = lru.insert_with_keys("huge".into(), 99, 2048);
        assert_eq!(evicted.len(), 1);
        assert_eq!(evicted[0].0, "huge");
        assert!(lru.get("a").is_some());
        assert!(lru.get("b").is_some());
        assert!(lru.get("huge").is_none());
        assert!(lru.current_bytes() <= 1024);
    }

    #[test]
    fn tz023_json_depth_limit() {
        let deep = format!("{}{}", "[".repeat(128), "]".repeat(128));
        assert!(JsonValue::parse(&deep).is_err());
    }

    #[test]
    fn tz024_json_invalid_surrogates_no_panic() {
        let v = JsonValue::parse(r#""\uD800\u0000""#).unwrap();
        assert_eq!(v.as_str(), Some("\u{FFFD}\0"));
        let lone_lo = JsonValue::parse(r#""\uDC00""#).unwrap();
        assert_eq!(lone_lo.as_str(), Some("\u{FFFD}"));
        let valid_pair = JsonValue::parse(r#""\uD83D\uDE00""#).unwrap();
        assert_eq!(valid_pair.as_str(), Some("\u{1F600}"));
    }

    #[test]
    fn tz034_config_finite_clamp() {
        assert_eq!(finite_clamp(f32::NAN, 1.0, 0.25, 2.0), 1.0);
        assert_eq!(finite_clamp(f32::INFINITY, 1.0, 0.25, 2.0), 1.0);
        assert_eq!(finite_clamp(-100.0, 1.0, 0.25, 2.0), 0.25);
        let cfg = AppConfig::default();
        assert!(cfg.default_playback_speed.is_finite());
    }
}
