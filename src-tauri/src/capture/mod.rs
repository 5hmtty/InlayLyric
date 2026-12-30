//! 音频采集模块：WASAPI 回环采集、环形缓冲与重采样。
//!
//! 模块划分：
//!
//! - [`devices`]：输出端点枚举与解析
//! - [`loopback`]：WASAPI 回环流
//! - [`ring`]：环形缓冲
//! - [`resample`]：线性重采样
//! - [`session`]：后台采集会话

pub mod devices;
pub mod loopback;
pub mod resample;
pub mod ring;
pub mod session;

pub use devices::OutputDevice;
pub use loopback::LoopbackCapture;
pub use ring::RingBuffer;
pub use session::CaptureSession;
