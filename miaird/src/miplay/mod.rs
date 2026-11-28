//! MiPlay legacy 协议栈（移植自 src/miair_play/miplay/）。

pub mod protocol;
pub mod safety;
pub mod control;
pub mod rtsp;
pub mod media;
pub mod wfd;
pub mod tcp;
// P13 多设备同步：组时间线（TIME_OFFSET 调度）与 40B UDP 校时服务
pub mod group;
pub mod timer_server;
