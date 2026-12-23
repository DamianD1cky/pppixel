use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SfxWaveform {
    Square,
    Pulse25,
    Triangle,
    Sawtooth,
    Noise,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SfxAsset {
    pub id: u32,
    pub name: String,
    pub preset: String,
    pub waveform: SfxWaveform,
    pub freq_start: f32,
    pub freq_end: f32,
    pub duration: f32,
    pub volume: f32,
    pub attack: f32,
    pub decay: f32,
    pub vibrato_hz: f32,
    pub vibrato_depth: f32,
    pub arpeggio_semitones: [i8; 3],
    pub bitcrush: u8,
}

impl SfxAsset {
    pub fn from_preset(id: u32, preset: &str) -> Self {
        match preset {
            "jump" => Self {
                id,
                name: "⬆ 像素跳跃".to_string(),
                preset: "jump".to_string(),
                waveform: SfxWaveform::Square,
                freq_start: 230.0,
                freq_end: 640.0,
                duration: 0.22,
                volume: 0.42,
                attack: 0.006,
                decay: 0.20,
                vibrato_hz: 0.0,
                vibrato_depth: 0.0,
                arpeggio_semitones: [0, 0, 0],
                bitcrush: 8,
            },
            "laser" => Self {
                id,
                name: "⚡ 激光射线".to_string(),
                preset: "laser".to_string(),
                waveform: SfxWaveform::Sawtooth,
                freq_start: 1220.0,
                freq_end: 170.0,
                duration: 0.24,
                volume: 0.4,
                attack: 0.004,
                decay: 0.22,
                vibrato_hz: 16.0,
                vibrato_depth: 26.0,
                arpeggio_semitones: [0, 0, 0],
                bitcrush: 7,
            },
            "hit" => Self {
                id,
                name: "💥 命中受击".to_string(),
                preset: "hit".to_string(),
                waveform: SfxWaveform::Noise,
                freq_start: 520.0,
                freq_end: 85.0,
                duration: 0.18,
                volume: 0.55,
                attack: 0.002,
                decay: 0.16,
                vibrato_hz: 0.0,
                vibrato_depth: 0.0,
                arpeggio_semitones: [0, 0, 0],
                bitcrush: 5,
            },
            "powerup" => Self {
                id,
                name: "✨ 升级强化".to_string(),
                preset: "powerup".to_string(),
                waveform: SfxWaveform::Square,
                freq_start: 440.0,
                freq_end: 880.0,
                duration: 0.42,
                volume: 0.42,
                attack: 0.008,
                decay: 0.38,
                vibrato_hz: 9.0,
                vibrato_depth: 14.0,
                arpeggio_semitones: [0, 4, 7],
                bitcrush: 8,
            },
            "blip" => Self {
                id,
                name: "💬 对话人声".to_string(),
                preset: "blip".to_string(),
                waveform: SfxWaveform::Triangle,
                freq_start: 540.0,
                freq_end: 470.0,
                duration: 0.055,
                volume: 0.32,
                attack: 0.003,
                decay: 0.048,
                vibrato_hz: 0.0,
                vibrato_depth: 0.0,
                arpeggio_semitones: [0, 0, 0],
                bitcrush: 10,
            },
            "explosion" => Self {
                id,
                name: "💣 复古爆炸".to_string(),
                preset: "explosion".to_string(),
                waveform: SfxWaveform::Noise,
                freq_start: 280.0,
                freq_end: 48.0,
                duration: 0.52,
                volume: 0.58,
                attack: 0.004,
                decay: 0.48,
                vibrato_hz: 6.0,
                vibrato_depth: 18.0,
                arpeggio_semitones: [0, -5, -12],
                bitcrush: 4,
            },
            _ => Self {
                id,
                name: "🪙 拾取金币".to_string(),
                preset: "coin".to_string(),
                waveform: SfxWaveform::Pulse25,
                freq_start: 988.0,
                freq_end: 1318.0,
                duration: 0.28,
                volume: 0.4,
                attack: 0.004,
                decay: 0.26,
                vibrato_hz: 0.0,
                vibrato_depth: 0.0,
                arpeggio_semitones: [0, 5, 12],
                bitcrush: 8,
            },
        }
    }

    pub fn default_bank() -> Vec<Self> {
        vec![
            Self::from_preset(401, "coin"),
            Self::from_preset(402, "jump"),
            Self::from_preset(403, "laser"),
            Self::from_preset(404, "hit"),
            Self::from_preset(405, "powerup"),
            Self::from_preset(406, "blip"),
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogueChoice {
    pub label: String,
    pub next_id: Option<String>,
    #[serde(default)]
    pub sfx_id: Option<u32>,
    #[serde(default)]
    pub world_effect: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogueNode {
    pub id: String,
    pub speaker: String,
    pub avatar: String,
    pub accent_color: String,
    pub text: String,
    #[serde(default)]
    pub voice_sfx_id: Option<u32>,
    #[serde(default)]
    pub choices: Vec<DialogueChoice>,
}

impl DialogueNode {
    pub fn default_story(template_name: &str) -> Vec<Self> {
        match template_name {
            "tactics" => vec![
                Self {
                    id: "intro".to_string(),
                    speaker: "战术指挥官 · 薇拉".to_string(),
                    avatar: "🎖".to_string(),
                    accent_color: "#f4c96b".to_string(),
                    text: "先遣机甲 A1 已就位。敌方结晶核心正位于东侧高地，我们需要立刻决定推进方案。".to_string(),
                    voice_sfx_id: Some(406),
                    choices: vec![
                        DialogueChoice {
                            label: "开启夜战模式，压制核心警报".to_string(),
                            next_id: Some("night_ops".to_string()),
                            sfx_id: Some(405),
                            world_effect: Some("night_on".to_string()),
                        },
                        DialogueChoice {
                            label: "正午强攻，直取敌方结晶".to_string(),
                            next_id: Some("day_assault".to_string()),
                            sfx_id: Some(403),
                            world_effect: Some("night_off".to_string()),
                        },
                    ],
                },
                Self {
                    id: "night_ops".to_string(),
                    speaker: "战术指挥官 · 薇拉".to_string(),
                    avatar: "🎖".to_string(),
                    accent_color: "#74beff".to_string(),
                    text: "照明弹已熄灭！利用高地石柱作为掩体，点击地面即可为机甲规划 A* 战术行军路径。".to_string(),
                    voice_sfx_id: Some(406),
                    choices: vec![DialogueChoice {
                        label: "收到，开始行动".to_string(),
                        next_id: None,
                        sfx_id: Some(401),
                        world_effect: None,
                    }],
                },
                Self {
                    id: "day_assault".to_string(),
                    speaker: "先遣机甲 A1".to_string(),
                    avatar: "🤖".to_string(),
                    accent_color: "#6be2be".to_string(),
                    text: "主炮充能完成，视野全开！绕开西南侧熔岩裂缝，直接突袭东侧高地！".to_string(),
                    voice_sfx_id: Some(406),
                    choices: vec![DialogueChoice {
                        label: "全军突击！".to_string(),
                        next_id: None,
                        sfx_id: Some(405),
                        world_effect: None,
                    }],
                },
            ],
            "platformer" => vec![
                Self {
                    id: "intro".to_string(),
                    speaker: "地牢守灯人".to_string(),
                    avatar: "🕯".to_string(),
                    accent_color: "#ff9e44".to_string(),
                    text: "前方深坑之下涌动着炽热熔岩，唯有跃过断崖、夺回秘宝水晶，方能平息古殿震动。".to_string(),
                    voice_sfx_id: Some(406),
                    choices: vec![
                        DialogueChoice {
                            label: "点亮火把，照亮地牢".to_string(),
                            next_id: Some("torch".to_string()),
                            sfx_id: Some(405),
                            world_effect: Some("night_off".to_string()),
                        },
                        DialogueChoice {
                            label: "拔剑启程（结束对话）".to_string(),
                            next_id: None,
                            sfx_id: Some(402),
                            world_effect: None,
                        },
                    ],
                },
                Self {
                    id: "torch".to_string(),
                    speaker: "地牢守灯人".to_string(),
                    avatar: "🕯".to_string(),
                    accent_color: "#6be2be".to_string(),
                    text: "按 A/D 移动、Space 跳跃。祝你好运，剑士！".to_string(),
                    voice_sfx_id: Some(406),
                    choices: vec![DialogueChoice {
                        label: "出发！".to_string(),
                        next_id: None,
                        sfx_id: Some(401),
                        world_effect: None,
                    }],
                },
            ],
            _ => vec![
                Self {
                    id: "intro".to_string(),
                    speaker: "钟楼守望者 · 老埃德".to_string(),
                    avatar: "🧙".to_string(),
                    accent_color: "#f4c96b".to_string(),
                    text: "欢迎来到星雾港镇，旅人！广场中央的水晶方碑今夜异常闪烁，东边木桥外的快艇也刚刚靠岸。".to_string(),
                    voice_sfx_id: Some(406),
                    choices: vec![
                        DialogueChoice {
                            label: "✨ 激发水晶方碑（触发魔力与夜幕）".to_string(),
                            next_id: Some("crystal".to_string()),
                            sfx_id: Some(405),
                            world_effect: Some("night_on".to_string()),
                        },
                        DialogueChoice {
                            label: "⛵ 打听东岸快艇与黄金宝箱".to_string(),
                            next_id: Some("harbor".to_string()),
                            sfx_id: Some(401),
                            world_effect: Some("night_off".to_string()),
                        },
                        DialogueChoice {
                            label: "先在镇上逛逛（关闭对话）".to_string(),
                            next_id: None,
                            sfx_id: Some(402),
                            world_effect: None,
                        },
                    ],
                },
                Self {
                    id: "crystal".to_string(),
                    speaker: "水晶方碑 · 共鸣".to_string(),
                    avatar: "💎".to_string(),
                    accent_color: "#5ce0f5".to_string(),
                    text: "嗡——淡青色星尘从方碑升腾而起！夜幕降临时，镇上的每一盏灯笼都会为旅人指引方向。".to_string(),
                    voice_sfx_id: Some(406),
                    choices: vec![
                        DialogueChoice {
                            label: "返回询问老埃德".to_string(),
                            next_id: Some("intro".to_string()),
                            sfx_id: Some(406),
                            world_effect: None,
                        },
                        DialogueChoice {
                            label: "收下祝福并启程".to_string(),
                            next_id: None,
                            sfx_id: Some(401),
                            world_effect: None,
                        },
                    ],
                },
                Self {
                    id: "harbor".to_string(),
                    speaker: "钟楼守望者 · 老埃德".to_string(),
                    avatar: "🧙".to_string(),
                    accent_color: "#6be2be".to_string(),
                    text: "木桥对岸的快艇和广场旁的宝箱都是原生的 .vox 体素资产！随时可以点顶部「体素」现改现看。".to_string(),
                    voice_sfx_id: Some(406),
                    choices: vec![DialogueChoice {
                        label: "太酷了，我去探索！".to_string(),
                        next_id: None,
                        sfx_id: Some(405),
                        world_effect: None,
                    }],
                },
            ],
        }
    }
}
