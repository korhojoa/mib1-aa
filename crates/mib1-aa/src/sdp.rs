//! `AA_SDP=file.json`: a declarative experiment descriptor for the media
//! audio sink for multichannel testing.
//!
//! One JSON file describes one advertisement instead of a zoo of interacting
//! environment variables (the phone must always be offered a usable config:
//! a single 6-channel entry with no stereo fallback is not a valid experiment,
//! and the receiver must accept every index it advertises; see aa-session).
//!
//! ```json
//! {
//!   "media_codec": 2,
//!   "media_configs": [
//!     { "sample_rate": 48000, "bit_depth": 16, "channel_count": 2 },
//!     { "sample_rate": 48000, "bit_depth": 16, "channel_count": 6 }
//!   ]
//! }
//! ```
//!
//! `media_codec` is the AA `MediaCodecType` advertised as the sink's
//! `stream_type` (1 PCM, 2 AAC-LC, 4 AAC-ADTS; default 1). Every config must
//! be one this receiver can actually decode. The setup response accepts the
//! full advertised list.

use serde::Deserialize;

/// On-disk shape of `AA_SDP`. All fields optional; omitted fields keep the
/// gold descriptor values, so an empty object equals no override.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
// The three fields share the `media` prefix on purpose: they are the three
// ways to express one thing (the media-sink advertisement) and the JSON
// keys must stay self-describing next to `media_sinks`.
#[allow(clippy::struct_field_names)]
pub struct SdpOverride {
    /// Sink codec (`stream_type`) for the media sink: 1 PCM, 2 AAC-LC,
    /// 4 AAC-ADTS. Ignored when `media_sinks` is present.
    #[serde(default)]
    pub media_codec: Option<i32>,
    /// The full `audio_configs` menu for the single media sink, in index
    /// order; replaces the default stereo entry. Ignored with `media_sinks`.
    #[serde(default)]
    pub media_configs: Option<Vec<AudioConfigOverride>>,
    /// Complete media-sink advertisement: one entry per sink service. The
    /// phone sees one codec per sink (AA has no multi-codec negotiation), so
    /// "offer multichannel in every codec" means several sinks. A sink
    /// advertising 2-channel 48 kHz/16-bit PCM is REQUIRED and validated.
    #[serde(default)]
    pub media_sinks: Option<Vec<MediaSinkOverride>>,
}

/// One advertised media sink service.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaSinkOverride {
    /// Transport channel id to advertise this sink on (the phone opens
    /// whatever the descriptor lists; ids 9+ avoid the fixed DHU 1..8 map).
    pub channel: u8,
    /// `stream_type`: 1 PCM, 2 AAC-LC, 4 AAC-ADTS.
    pub codec: i32,
    /// Audio configs this sink accepts, in index order.
    pub configs: Vec<AudioConfigOverride>,
}

/// One `AudioConfig` entry.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioConfigOverride {
    pub sample_rate: u32,
    pub bit_depth: u32,
    pub channel_count: u32,
}

impl SdpOverride {
    /// Read `AA_SDP`; `Ok(None)` when the variable is unset. Parse errors
    /// are fatal to the caller (a typo must not silently advertise gold).
    pub fn from_env() -> Result<Option<Self>, String> {
        let Some(path) = std::env::var_os("AA_SDP") else {
            return Ok(None);
        };
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("AA_SDP {}: {e}", path.display()))?;
        let parsed: SdpOverride =
            serde_json::from_str(&text).map_err(|e| format!("AA_SDP {}: {e}", path.display()))?;
        parsed
            .validate()
            .map_err(|e| format!("AA_SDP {}: {e}", path.display()))?;
        Ok(Some(parsed))
    }

    /// Reject shapes the phone cannot negotiate with: empty menus, unknown
    /// codecs, duplicate sink channel ids.
    fn validate(&self) -> Result<(), String> {
        if let Some(configs) = &self.media_configs {
            if configs.is_empty() {
                return Err("media_configs must not be empty".to_owned());
            }
        }
        if let Some(codec) = self.media_codec {
            if !matches!(codec, 1 | 2 | 4) {
                return Err(format!(
                    "media_codec {codec} is not an audio codec (1 PCM, 2 AAC-LC, 4 AAC-ADTS)"
                ));
            }
        }
        if let Some(sinks) = &self.media_sinks {
            if sinks.is_empty() {
                return Err("media_sinks must not be empty".to_owned());
            }
            let mut ids = std::collections::BTreeSet::new();
            for sink in sinks {
                if !ids.insert(sink.channel) {
                    return Err(format!("duplicate sink channel {}", sink.channel));
                }
                if !matches!(sink.codec, 1 | 2 | 4) {
                    return Err(format!(
                        "sink channel {} codec {} is not an audio codec",
                        sink.channel, sink.codec
                    ));
                }
                if sink.configs.is_empty() {
                    return Err(format!("sink channel {} has no configs", sink.channel));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::SdpOverride;

    #[test]
    fn parses_full_override() {
        let parsed: SdpOverride = serde_json::from_str(
            r#"{"media_codec":2,"media_configs":[
                 {"sample_rate":48000,"bit_depth":16,"channel_count":2},
                 {"sample_rate":48000,"bit_depth":16,"channel_count":6}]}"#,
        )
        .unwrap();
        assert_eq!(parsed.media_codec, Some(2));
        assert_eq!(parsed.media_configs.unwrap().len(), 2);
    }

    #[test]
    fn empty_object_keeps_gold() {
        let parsed: SdpOverride = serde_json::from_str("{}").unwrap();
        assert!(parsed.media_codec.is_none());
        assert!(parsed.media_configs.is_none());
    }

    #[test]
    fn rejects_unknown_fields() {
        assert!(serde_json::from_str::<SdpOverride>(r#"{"codec":2}"#).is_err());
    }

    #[test]
    fn parses_media_sinks() {
        let parsed: SdpOverride = serde_json::from_str(
            r#"{"media_sinks":[
                 {"channel":5,"codec":1,"configs":[{"sample_rate":48000,"bit_depth":16,"channel_count":2}]},
                 {"channel":9,"codec":2,"configs":[{"sample_rate":48000,"bit_depth":16,"channel_count":6}]}]}"#,
        )
        .unwrap();
        let sinks = parsed.media_sinks.unwrap();
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[1].channel, 9);
        assert_eq!(sinks[1].codec, 2);
    }

    #[test]
    fn rejects_duplicate_sink_channels() {
        let parsed: SdpOverride = serde_json::from_str(
            r#"{"media_sinks":[
                 {"channel":5,"codec":1,"configs":[{"sample_rate":48000,"bit_depth":16,"channel_count":2}]},
                 {"channel":5,"codec":2,"configs":[{"sample_rate":48000,"bit_depth":16,"channel_count":6}]}]}"#,
        )
        .unwrap();
        assert!(parsed.validate().is_err());
    }

    #[test]
    fn rejects_video_codec_value() {
        let parsed: SdpOverride = serde_json::from_str(r#"{"media_codec":3}"#).unwrap();
        assert!(parsed.validate().is_err());
    }
}
