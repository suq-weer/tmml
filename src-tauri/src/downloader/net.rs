use anyhow::{Ok, Result};
use reqwest::{self, Client};
use serde::de::DeserializeOwned;
use std::{fmt::Debug, sync::LazyLock, time::Duration};
use tracing;

static HTTP_CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .expect("构建 HTTP 客户端失败")
});

pub async fn fetch_and_parse_json<T: DeserializeOwned + Debug>(url: &str) -> Result<T> {
    let client = HTTP_CLIENT.clone();

    // 直接利用 reqwest 的泛型 json() 方法，它内部会自动匹配传入的 T 类型
    let data: reqwest::Response = client.get(url).send().await?;
    let data_text = data.text().await?;

    match serde_json::from_str::<T>(&data_text) {
        std::result::Result::Ok(v) => {
            return Ok(v);
        }
        Err(e) => {
            // 服务端可能返回任意文本；不把响应内容或带上下文的解析错误写入日志。
            tracing::error!(line = e.line(), column = e.column(), "版本 JSON 解析失败");
            anyhow::bail!("解析 version.json 时遇到错误");
        }
    }
}
