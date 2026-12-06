//! Cloudflare DNS API 模块。

pub mod client;
pub mod records;
pub mod validator;

pub use records::DnsService;
