//! P12 标准 AP2 audio-only 发送端（feature `ap2_std` 门控）。
//!
//! 与 `audio/ap2.rs`（私有简化兼容路径）完全隔离：本模块实现报告 02 §5–§7 的
//! 标准 HAP 配对 + 加密 RTSP + ChaCha20-Poly1305 音频 AEAD。
//! 协议事实来源与置信度见 `docs/plan/p12-ap2-standard-design.md`。
//!
//! 当前进度（P12 分阶段）：
//! - [x] S1 依赖 vendoring（chacha20poly1305 0.10.1）
//! - [x] S3 加密 RTSP 帧层（`rtsp_crypto`）—— 本模块首个可独立验证单元
//! - [ ] S2 hap.rs / S4 plist.rs / S5 sender.rs / S6 alac+aead / S7 OutputCtrl

pub mod rtsp_crypto;
pub mod tlv8;
pub mod audio_aead;
pub mod hap;
pub mod plist;
