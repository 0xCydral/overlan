//! Which hardware encoders there are, the order they are tried in, and what
//! `OVERLAN_PLAY_ENCODER` can ask for. No Windows calls here, so the choices
//! are tested everywhere.

#![cfg_attr(not(windows), allow(dead_code))] // only the tests use it off Windows

use std::fmt;

use super::Codec;

/// One way of encoding on the GPU. A card's HEVC encoder is one of its own: it
/// fails, crashes and proves too slow apart from the H.264 one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    /// NVIDIA's own runtime (`nvEncodeAPI64.dll`).
    Nvenc,
    /// The same, making HEVC.
    NvencHevc,
    /// AMD's own runtime (`amfrt64.dll`).
    Amf,
    /// The same, making HEVC.
    AmfHevc,
    /// Intel's own runtime (oneVPL or Media SDK).
    Vpl,
    /// The hardware encoder Media Foundation offers (whatever GPU).
    MediaFoundation,
}

impl Kind {
    /// The name the logs, the crash notes and (H.264 only)
    /// `OVERLAN_PLAY_ENCODER` use.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Nvenc => "nvenc",
            Self::NvencHevc => "nvenc-hevc",
            Self::Amf => "amf",
            Self::AmfHevc => "amf-hevc",
            Self::Vpl => "vpl",
            Self::MediaFoundation => "mf",
        }
    }

    /// What it makes.
    pub(super) fn codec(self) -> Codec {
        match self {
            Self::NvencHevc | Self::AmfHevc => Codec::Hevc,
            Self::Nvenc | Self::Amf | Self::Vpl | Self::MediaFoundation => Codec::H264,
        }
    }

    /// The HEVC encoder of the same runtime, if it has one here.
    fn hevc(self) -> Option<Self> {
        match self {
            Self::Nvenc => Some(Self::NvencHevc),
            Self::Amf => Some(Self::AmfHevc),
            _ => None,
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The maker of a graphics card, from its PCI vendor id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}

impl Vendor {
    pub(super) fn from_id(id: u32) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            _ => Self::Other,
        }
    }

    /// The native encoder of this maker's cards.
    pub(super) fn native(self) -> Option<Kind> {
        match self {
            Self::Nvidia => Some(Kind::Nvenc),
            Self::Amd => Some(Kind::Amf),
            Self::Intel => Some(Kind::Vpl),
            Self::Other => None,
        }
    }
}

/// The codecs a stream's encoder is looked for in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Codecs {
    H264,
    /// The HEVC encoders, then all of the H.264 ones.
    HevcFirst,
    /// The HEVC encoders alone: an H.264 one is at work already.
    HevcOnly,
}

/// The codec the tester asks for (`OVERLAN_PLAY_CODEC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CodecChoice {
    /// HEVC where every viewer takes it and an encoder keeps up.
    Auto,
    H264,
    /// As `Auto`, whatever the HEVC encoder's speed.
    Hevc,
}

impl CodecChoice {
    pub(super) fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Some(Self::Auto),
            "h264" => Some(Self::H264),
            "hevc" => Some(Self::Hevc),
            _ => None,
        }
    }
}

/// The encoder the tester asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    /// The best hardware encoder if it suits and keeps up, else the CPU.
    Auto,
    Cpu,
    /// The best hardware encoder whatever its speed (the CPU if none works).
    Hardware,
    /// This one only (the CPU if it does not work), whatever its speed.
    Only(Kind),
}

impl Choice {
    pub(super) fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Some(Self::Auto),
            "cpu" | "software" | "openh264" => Some(Self::Cpu),
            "hardware" | "gpu" => Some(Self::Hardware),
            "nvenc" | "nvidia" => Some(Self::Only(Kind::Nvenc)),
            "amf" | "amd" => Some(Self::Only(Kind::Amf)),
            "vpl" | "qsv" | "intel" => Some(Self::Only(Kind::Vpl)),
            "mf" | "mft" | "mediafoundation" => Some(Self::Only(Kind::MediaFoundation)),
            _ => None,
        }
    }

    /// Whether the speed check against the CPU applies.
    pub(super) fn timed(self) -> bool {
        self == Self::Auto
    }

    /// The hardware encoders to try, best first, given the makers of this
    /// PC's graphics cards in order of preference (the strongest card first).
    pub(super) fn plan(self, cards: &[Vendor]) -> Vec<Kind> {
        match self {
            Self::Cpu => Vec::new(),
            Self::Only(kind) => vec![kind],
            Self::Auto | Self::Hardware => {
                let mut plan: Vec<Kind> = Vec::new();
                for kind in cards.iter().filter_map(|vendor| vendor.native()) {
                    if !plan.contains(&kind) {
                        plan.push(kind);
                    }
                }
                plan.push(Kind::MediaFoundation);
                plan
            }
        }
    }

    /// [`Self::plan`] for `codecs`: the HEVC encoders come in the order of
    /// the same cards' H.264 ones.
    pub(super) fn plan_for(self, codecs: Codecs, cards: &[Vendor]) -> Vec<Kind> {
        let h264 = self.plan(cards);
        let hevc = h264.iter().filter_map(|kind| kind.hevc());
        match codecs {
            Codecs::H264 => h264,
            Codecs::HevcOnly => hevc.collect(),
            Codecs::HevcFirst => hevc.chain(h264.iter().copied()).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_parse() {
        assert_eq!(Choice::parse(""), Some(Choice::Auto));
        assert_eq!(Choice::parse(" CPU "), Some(Choice::Cpu));
        assert_eq!(Choice::parse("hardware"), Some(Choice::Hardware));
        assert_eq!(Choice::parse("NVENC"), Some(Choice::Only(Kind::Nvenc)));
        assert_eq!(Choice::parse("amf"), Some(Choice::Only(Kind::Amf)));
        assert_eq!(Choice::parse("vpl"), Some(Choice::Only(Kind::Vpl)));
        assert_eq!(Choice::parse("mf"), Some(Choice::Only(Kind::MediaFoundation)));
        assert_eq!(Choice::parse("quantum"), None);
    }

    #[test]
    fn the_cards_decide_the_order() {
        let both = [Vendor::Nvidia, Vendor::Intel];
        assert_eq!(
            Choice::Auto.plan(&both),
            vec![Kind::Nvenc, Kind::Vpl, Kind::MediaFoundation]
        );
        // A second card of a maker does not repeat its encoder.
        assert_eq!(
            Choice::Auto.plan(&[Vendor::Amd, Vendor::Amd]),
            vec![Kind::Amf, Kind::MediaFoundation]
        );
        // Unknown cards and no card at all still get Media Foundation.
        assert_eq!(
            Choice::Hardware.plan(&[Vendor::Other]),
            vec![Kind::MediaFoundation]
        );
        assert_eq!(Choice::Auto.plan(&[]), vec![Kind::MediaFoundation]);
        // Forcing one asks for that one alone; the CPU for none.
        assert_eq!(Choice::Only(Kind::Vpl).plan(&both), vec![Kind::Vpl]);
        assert_eq!(Choice::Cpu.plan(&both), Vec::<Kind>::new());
    }

    #[test]
    fn hevc_comes_first_in_the_order_of_the_cards() {
        let both = [Vendor::Nvidia, Vendor::Amd];
        assert_eq!(
            Choice::Auto.plan_for(Codecs::HevcFirst, &both),
            vec![
                Kind::NvencHevc,
                Kind::AmfHevc,
                Kind::Nvenc,
                Kind::Amf,
                Kind::MediaFoundation
            ]
        );
        assert_eq!(
            Choice::Auto.plan_for(Codecs::HevcOnly, &both),
            vec![Kind::NvencHevc, Kind::AmfHevc]
        );
        assert_eq!(
            Choice::Auto.plan_for(Codecs::H264, &both),
            Choice::Auto.plan(&both)
        );
        // One card alone, then its own H.264.
        assert_eq!(
            Choice::Only(Kind::Amf).plan_for(Codecs::HevcFirst, &both),
            vec![Kind::AmfHevc, Kind::Amf]
        );
        // Intel, Media Foundation and the CPU have none.
        assert_eq!(
            Choice::Auto.plan_for(Codecs::HevcFirst, &[Vendor::Intel]),
            vec![Kind::Vpl, Kind::MediaFoundation]
        );
        assert_eq!(Choice::Cpu.plan_for(Codecs::HevcFirst, &both), Vec::<Kind>::new());
    }

    #[test]
    fn codec_choices_parse() {
        assert_eq!(CodecChoice::parse(""), Some(CodecChoice::Auto));
        assert_eq!(CodecChoice::parse(" H264 "), Some(CodecChoice::H264));
        assert_eq!(CodecChoice::parse("hevc"), Some(CodecChoice::Hevc));
        assert_eq!(CodecChoice::parse("av1"), None);
    }

    #[test]
    fn only_auto_is_timed() {
        assert!(Choice::Auto.timed());
        assert!(!Choice::Hardware.timed());
        assert!(!Choice::Only(Kind::Amf).timed());
    }

    #[test]
    fn vendors_map_to_their_runtime() {
        assert_eq!(Vendor::from_id(0x10DE).native(), Some(Kind::Nvenc));
        assert_eq!(Vendor::from_id(0x1002).native(), Some(Kind::Amf));
        assert_eq!(Vendor::from_id(0x8086).native(), Some(Kind::Vpl));
        assert_eq!(Vendor::from_id(0x1414).native(), None);
    }
}
