//! MiAirPlay 桥接守护进程（Rust 移植）。
//!
//! 行为规范是同仓库的 Python 实现（src/miair_play/）——它已被真机逆向验证；
//! 本 crate 的移植原则是「字节级一致优先，风格其次」。每个模块头部标注了
//! 对应的 Python 源文件与已知的语义陷阱。

pub mod artwork;
pub mod audio;
pub mod dacp;
pub mod discovery;
pub mod identity;
pub mod instance;
pub mod lyra;
pub mod devices;
pub mod miplay;
pub mod web;

/// 版本号（与 compose 镜像标签联动）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
