//! 敏感字段加密存储（AES-256-GCM）。
//!
//! 主密钥保存在 `data/secret.key`（32 字节随机数），也可通过环境变量
//! `CFT_SECRET_KEY`（Base64）注入，便于容器化部署。密文格式：
//! `enc:v1:<base64(nonce || ciphertext || tag)>`。

use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rand::RngCore;

use crate::common::error::{AppError, AppResult};

const PREFIX: &str = "enc:v1:";

#[derive(Clone)]
pub struct SecretCrypto {
    key: [u8; 32],
}

impl SecretCrypto {
    pub fn init(data_dir: &Path) -> AppResult<Self> {
        if let Ok(raw) = std::env::var("CFT_SECRET_KEY") {
            let decoded = STANDARD
                .decode(raw.trim())
                .map_err(|_| AppError::internal("CFT_SECRET_KEY 不是合法的 Base64"))?;
            let key: [u8; 32] = decoded
                .try_into()
                .map_err(|_| AppError::internal("CFT_SECRET_KEY 必须为 32 字节"))?;
            return Ok(Self { key });
        }

        std::fs::create_dir_all(data_dir)?;
        let path = data_dir.join("secret.key");
        if path.exists() {
            let bytes = std::fs::read(&path)?;
            let key: [u8; 32] = bytes.try_into().map_err(|_| {
                AppError::internal("data/secret.key 长度异常，请恢复备份或删除后重新配置凭证")
            })?;
            return Ok(Self { key });
        }

        let mut key = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut key);
        std::fs::write(&path, key)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        tracing::info!("已生成新的本地加密主密钥：{}", path.display());
        Ok(Self { key })
    }

    pub fn is_encrypted(value: &str) -> bool {
        value.starts_with(PREFIX)
    }

    pub fn encrypt(&self, plaintext: &str) -> AppResult<String> {
        if plaintext.is_empty() {
            return Ok(String::new());
        }
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|_| AppError::internal("加密器初始化失败"))?;
        let mut nonce_bytes = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|_| AppError::internal("敏感字段加密失败"))?;
        let mut payload = Vec::with_capacity(12 + ciphertext.len());
        payload.extend_from_slice(&nonce_bytes);
        payload.extend_from_slice(&ciphertext);
        Ok(format!("{PREFIX}{}", STANDARD.encode(payload)))
    }

    pub fn decrypt(&self, stored: &str) -> AppResult<String> {
        if stored.is_empty() {
            return Ok(String::new());
        }
        if !Self::is_encrypted(stored) {
            // 兼容手工写入的明文配置，保存时会自动转为密文。
            return Ok(stored.to_string());
        }
        let raw = STANDARD
            .decode(stored.trim_start_matches(PREFIX))
            .map_err(|_| AppError::internal("敏感字段密文格式损坏"))?;
        if raw.len() <= 12 {
            return Err(AppError::internal("敏感字段密文长度异常"));
        }
        let (nonce_bytes, ciphertext) = raw.split_at(12);
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|_| AppError::internal("加密器初始化失败"))?;
        let plaintext = cipher
            .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
            .map_err(|_| {
                AppError::internal("敏感字段解密失败，主密钥可能已更换，请重新配置凭证")
            })?;
        String::from_utf8(plaintext).map_err(|_| AppError::internal("敏感字段不是合法 UTF-8"))
    }
}
