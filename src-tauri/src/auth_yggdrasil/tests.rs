use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

const PNG_BYTES: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, b'H', b'D',
    b'R',
];

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("tmml-yggdrasil-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn test_store() -> (TempDir, Store) {
    let dir = TempDir::new();
    let store = Store::new(dir.0.clone());
    (dir, store)
}

fn sample_provider(api_url: &str) -> Provider {
    Provider {
        id: "test-provider".to_owned(),
        name: "Test".to_owned(),
        api_url: api_url.to_owned(),
        description: None,
        built_in: false,
        icon: None,
    }
}

fn png_data_url() -> String {
    icons::icon_data_url(PNG_BYTES).unwrap()
}

fn textures_property(payload: serde_json::Value) -> RawProperty {
    RawProperty {
        name: "textures".to_owned(),
        value: STANDARD.encode(payload.to_string()),
    }
}

// | URL 校验 |

#[test]
fn normalizes_valid_https_api_urls() {
    assert_eq!(
        normalize_api_url("https://littleskin.cn/api/yggdrasil").unwrap(),
        "https://littleskin.cn/api/yggdrasil"
    );
    assert_eq!(
        normalize_api_url("  HTTPS://LittleSkin.CN/api/yggdrasil/  ").unwrap(),
        "https://littleskin.cn/api/yggdrasil"
    );
    assert_eq!(
        normalize_api_url("https://example.com:443/api/").unwrap(),
        "https://example.com/api"
    );
    assert_eq!(
        normalize_api_url("https://example.com:8443").unwrap(),
        "https://example.com:8443"
    );
    assert_eq!(
        normalize_api_url("https://example.com/").unwrap(),
        "https://example.com"
    );
    assert!(is_safe_api_url("https://example.com/api/yggdrasil"));
    assert!(is_safe_api_url(LITTLESKIN_API_URL));
}

#[test]
fn rejects_unsafe_api_urls_without_echoing_credentials() {
    for raw in [
        "",
        "   ",
        "http://example.com/api",
        "ftp://example.com/api",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https://",
        "https://?x=1",
        "https://user:topsecret@example.com/api",
        "https://user@example.com/api",
        "https://example.com/api?token=topsecret",
        "https://example.com/api#fragment",
        "https://example.com/a b",
        "https://example.com/api\npath",
    ] {
        let result = normalize_api_url(raw);
        assert!(result.is_err(), "should reject {raw:?}");
        let message = result.unwrap_err().to_string();
        assert!(!message.contains("topsecret"), "leaked credentials: {message}");
    }
    let too_long = format!("https://example.com/{}", "a".repeat(MAX_API_URL_LEN));
    assert!(normalize_api_url(&too_long).is_err());
    assert!(!is_safe_api_url("http://example.com"));
}

#[test]
fn endpoint_joining_has_no_double_slash() {
    assert_eq!(
        endpoint("https://example.com/api/yggdrasil", "authserver/authenticate"),
        "https://example.com/api/yggdrasil/authserver/authenticate"
    );
    assert_eq!(
        endpoint("https://example.com/", "/authserver/refresh"),
        "https://example.com/authserver/refresh"
    );
}

// | JSON 形状与脱敏 |

#[test]
fn provider_json_is_camel_case_and_omits_empty_optional_fields() {
    let minimal = Provider {
        id: "abc".to_owned(),
        name: "示例".to_owned(),
        api_url: "https://example.com/api".to_owned(),
        description: None,
        built_in: false,
        icon: None,
    };
    let value = serde_json::to_value(&minimal).unwrap();
    assert_eq!(
        value,
        serde_json::json!({
            "id": "abc",
            "name": "示例",
            "apiUrl": "https://example.com/api",
            "builtIn": false
        })
    );
    // 反序列化时可选字段缺失也能工作
    let parsed: Provider = serde_json::from_value(value).unwrap();
    assert_eq!(parsed, minimal);

    let full = Provider {
        description: Some("说明".to_owned()),
        built_in: true,
        icon: Some(png_data_url()),
        ..minimal.clone()
    };
    let value = serde_json::to_value(&full).unwrap();
    assert_eq!(value["description"], "说明");
    assert_eq!(value["builtIn"], true);
    assert!(value["icon"].as_str().unwrap().starts_with("data:image/png;base64,"));
    assert!(value.get("api_url").is_none());
}

#[test]
fn status_and_login_json_share_the_camel_case_wire_shape() {
    let status = ProviderStatus {
        id: "x".to_owned(),
        reachable: true,
        latency_ms: Some(12),
    };
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        serde_json::json!({"id": "x", "reachable": true, "latencyMs": 12})
    );
    let unreachable = ProviderStatus {
        id: "x".to_owned(),
        reachable: false,
        latency_ms: None,
    };
    assert_eq!(
        serde_json::to_value(&unreachable).unwrap(),
        serde_json::json!({"id": "x", "reachable": false})
    );

    let login = YggLogin {
        access_token: "SECRET_ACCESS".to_owned(),
        client_token: "SECRET_CLIENT".to_owned(),
        profiles: vec![YggProfile {
            uuid: "0123456789abcdef0123456789abcdef".to_owned(),
            name: "Alex".to_owned(),
            skin_url: Some("https://example.com/skin.png".to_owned()),
            skin_model: Some("alex".to_owned()),
        }],
    };
    let value = serde_json::to_value(&login).unwrap();
    assert_eq!(value["accessToken"], "SECRET_ACCESS");
    assert_eq!(value["clientToken"], "SECRET_CLIENT");
    assert_eq!(value["profiles"][0]["skinUrl"], "https://example.com/skin.png");
    assert_eq!(value["profiles"][0]["skinModel"], "alex");
    assert!(value["profiles"][0].get("skin_model").is_none());

    let debug = format!("{login:?}");
    assert!(!debug.contains("SECRET_ACCESS"));
    assert!(!debug.contains("SECRET_CLIENT"));
    assert!(debug.contains("<redacted>"));

    let no_skin = YggProfile {
        uuid: "u".to_owned(),
        name: "n".to_owned(),
        skin_url: None,
        skin_model: None,
    };
    let value = serde_json::to_value(&no_skin).unwrap();
    assert!(value.get("skinUrl").is_none());
    assert!(value.get("skinModel").is_none());
}

// | 供应商持久化 |

#[test]
fn list_starts_with_builtin_littleskin_when_no_custom_config_exists() {
    let (_dir, store) = test_store();
    let providers = store.list_unlocked().unwrap();
    assert_eq!(providers.len(), 1);
    let builtin = &providers[0];
    assert_eq!(builtin.id, LITTLESKIN_ID);
    assert_eq!(builtin.name, LITTLESKIN_NAME);
    assert_eq!(builtin.api_url, LITTLESKIN_API_URL);
    assert!(builtin.built_in);
    assert!(builtin.icon.is_none());
    assert!(!store.providers_path().exists());
}

#[test]
fn insert_persists_business_fields_only_and_survives_reload() {
    let (dir, store) = test_store();
    let added = store
        .insert_provider(
            "  我的皮肤站  ".to_owned(),
            "https://skin.example.com/api/yggdrasil/".to_owned(),
            Some("  自建站点  ".to_owned()),
        )
        .unwrap();
    assert_eq!(added.name, "我的皮肤站");
    assert_eq!(added.api_url, "https://skin.example.com/api/yggdrasil");
    assert_eq!(added.description.as_deref(), Some("自建站点"));
    assert!(!added.built_in);
    assert!(added.icon.is_none());
    assert!(valid_provider_id(&added.id));
    assert_ne!(added.id, LITTLESKIN_ID);

    // providers.json 只保存自定义供应商的业务字段（无内置、无 icon、camelCase）
    let raw = fs::read_to_string(store.providers_path()).unwrap();
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["version"], 1);
    assert_eq!(value["providers"].as_array().unwrap().len(), 1);
    let stored = &value["providers"][0];
    assert_eq!(stored["id"], added.id.as_str());
    assert_eq!(stored["name"], "我的皮肤站");
    assert_eq!(stored["apiUrl"], "https://skin.example.com/api/yggdrasil");
    assert_eq!(stored["description"], "自建站点");
    assert!(stored.get("builtIn").is_none());
    assert!(stored.get("icon").is_none());

    // 新 Store 实例重新从磁盘读取
    let reloaded = Store::new(dir.0.clone());
    let providers = reloaded.list_unlocked().unwrap();
    assert_eq!(providers.len(), 2);
    assert_eq!(providers[0].id, LITTLESKIN_ID);
    assert_eq!(providers[1], added);
    assert_eq!(reloaded.find_unlocked(&added.id).unwrap(), Some(added.clone()));
    assert_eq!(reloaded.find_unlocked(LITTLESKIN_ID).unwrap().unwrap().built_in, true);
    assert_eq!(reloaded.find_unlocked("missing").unwrap(), None);
    assert_eq!(reloaded.find_unlocked("../escape").unwrap(), None);
}

#[test]
fn insert_rejects_duplicate_urls_and_invalid_inputs() {
    let (_dir, store) = test_store();
    let first = store
        .insert_provider(
            "A".to_owned(),
            "https://a.example.com/api".to_owned(),
            None,
        )
        .unwrap();
    // 同 URL（尾部斜杠 / 主机大小写归一化后相同）拒绝
    for url in [
        "https://a.example.com/api",
        "https://a.example.com/api/",
        "HTTPS://A.EXAMPLE.COM/api",
    ] {
        let error = store
            .insert_provider("B".to_owned(), url.to_owned(), None)
            .unwrap_err();
        assert!(error.to_string().contains("已存在"), "{error}");
    }
    // 内置 LittleSkin 的 URL 不允许重复添加
    let error = store
        .insert_provider("LittleSkin Copy".to_owned(), LITTLESKIN_API_URL.to_owned(), None)
        .unwrap_err();
    assert!(error.to_string().contains("已存在"));
    // 同名不同 URL 允许
    let second = store
        .insert_provider(
            "A".to_owned(),
            "https://b.example.com/api".to_owned(),
            None,
        )
        .unwrap();
    assert_ne!(first.id, second.id);

    // 非法名称/描述/地址
    assert!(store
        .insert_provider("   ".to_owned(), "https://c.example.com/api".to_owned(), None)
        .is_err());
    assert!(store
        .insert_provider("x".repeat(MAX_NAME_CHARS + 1), "https://c.example.com/api".to_owned(), None)
        .is_err());
    assert!(store
        .insert_provider("bad\nname".to_owned(), "https://c.example.com/api".to_owned(), None)
        .is_err());
    assert!(store
        .insert_provider("ok".to_owned(), "http://c.example.com/api".to_owned(), None)
        .is_err());
    assert!(store
        .insert_provider(
            "ok".to_owned(),
            "https://c.example.com/api".to_owned(),
            Some("x".repeat(MAX_DESCRIPTION_CHARS + 1))
        )
        .is_err());
    assert!(store
        .insert_provider(
            "ok".to_owned(),
            "https://c.example.com/api".to_owned(),
            Some("line1\nline2".to_owned())
        )
        .is_ok());
    // 空描述归一化为 None
    let empty_desc = store
        .insert_provider(
            "empty-desc".to_owned(),
            "https://d.example.com/api".to_owned(),
            Some("   ".to_owned()),
        )
        .unwrap();
    assert!(empty_desc.description.is_none());
    assert_eq!(store.list_unlocked().unwrap().len(), 5);
}

#[test]
fn invalid_or_corrupt_store_is_reported_and_never_overwritten() {
    for content in [
        "{not json",
        r#"{"version":99,"providers":[]}"#,
        r#"{"version":1,"providers":[{"id":"littleskin","name":"Fake","apiUrl":"https://x.example/api"}]}"#,
        r#"{"version":1,"providers":[{"id":"Bad_ID","name":"X","apiUrl":"https://x.example/api"}]}"#,
        r#"{"version":1,"providers":[{"id":"a","name":"X","apiUrl":"http://x.example/api"}]}"#,
        r#"{"version":1,"providers":[{"id":"a","name":"X","apiUrl":"https://x.example/api"},{"id":"b","name":"Y","apiUrl":"https://x.example/api/"}]}"#,
        r#"{"version":1,"providers":[{"id":"a","name":"X","apiUrl":"https://x.example/a"},{"id":"a","name":"Y","apiUrl":"https://x.example/b"}]}"#,
        r#"{"version":1,"providers":[{"id":"a","name":" ","apiUrl":"https://x.example/a"}]}"#,
    ] {
        let (_dir, store) = test_store();
        fs::write(store.providers_path(), content).unwrap();
        assert!(store.list_unlocked().is_err(), "should reject {content}");
        let result = store.insert_provider(
            "New".to_owned(),
            "https://new.example/api".to_owned(),
            None,
        );
        assert!(result.is_err());
        // 原文件保持不变
        assert_eq!(fs::read_to_string(store.providers_path()).unwrap(), content);
    }
}

// | 删除与并发 |

#[test]
fn remove_rejects_builtin_and_in_use_atomically() {
    let (_dir, store) = test_store();
    let a = store
        .insert_provider("A".to_owned(), "https://a.example/api".to_owned(), None)
        .unwrap();
    let b = store
        .insert_provider("B".to_owned(), "https://b.example/api".to_owned(), None)
        .unwrap();
    let none = HashSet::new();

    // 内置不可删除
    assert!(store.remove(vec![LITTLESKIN_ID.to_owned()], &none).is_err());
    // 批量中只要有一个 in_use 就整批拒绝
    let in_use: HashSet<String> = [b.id.clone()].into_iter().collect();
    let error = store
        .remove(vec![a.id.clone(), b.id.clone(), "unknown".to_owned()], &in_use)
        .unwrap_err();
    assert!(error.to_string().contains("使用"));
    let remaining: Vec<String> = store
        .list_unlocked()
        .unwrap()
        .into_iter()
        .map(|provider| provider.id)
        .collect();
    assert!(remaining.contains(&a.id));
    assert!(remaining.contains(&b.id));
    // 非法 id 整批拒绝
    assert!(store
        .remove(vec![a.id.clone(), "../bad".to_owned()], &none)
        .is_err());
    assert!(store.find_unlocked(&a.id).unwrap().is_some());
}

#[test]
fn remove_is_idempotent_unknown_safe_and_cleans_icon_cache() {
    let (_dir, store) = test_store();
    let a = store
        .insert_provider("A".to_owned(), "https://a.example/api".to_owned(), None)
        .unwrap();
    let b = store
        .insert_provider("B".to_owned(), "https://b.example/api".to_owned(), None)
        .unwrap();
    let icon = png_data_url();
    assert!(store.commit_icon(&a.id, &a.api_url, &icon));
    assert!(store.commit_icon(&b.id, &b.api_url, &icon));
    assert!(store.list_unlocked().unwrap()[1].icon.as_deref() == Some(icon.as_str()));

    let none = HashSet::new();
    store
        .remove(vec!["unknown".to_owned(), a.id.clone()], &none)
        .unwrap();
    assert!(store.find_unlocked(&a.id).unwrap().is_none());
    assert!(store.find_unlocked(&b.id).unwrap().is_some());
    let a_cache = icons::icon_cache_path(&store.icons_dir(), &a.id).unwrap();
    let b_cache = icons::icon_cache_path(&store.icons_dir(), &b.id).unwrap();
    assert!(!a_cache.exists());
    assert!(b_cache.exists());

    // 再删一次同一 id（或不存在 id）幂等成功
    store.remove(vec![a.id.clone()], &none).unwrap();
    store.remove(vec!["unknown".to_owned()], &none).unwrap();
    store.remove(vec![], &none).unwrap();
    // 重复 id 不报错
    store
        .remove(vec![b.id.clone(), b.id.clone()], &none)
        .unwrap();
    assert_eq!(store.list_unlocked().unwrap().len(), 1);
    assert!(!b_cache.exists());
}

#[test]
fn late_icon_commit_after_removal_cannot_resurrect_cache() {
    let (_dir, store) = test_store();
    let provider = store
        .insert_provider("A".to_owned(), "https://a.example/api".to_owned(), None)
        .unwrap();
    let icon = png_data_url();
    let cache = icons::icon_cache_path(&store.icons_dir(), &provider.id).unwrap();

    // 删除后“迟到的”图标提交被拒绝，不产生缓存文件
    store
        .remove(vec![provider.id.clone()], &HashSet::new())
        .unwrap();
    assert!(!store.commit_icon(&provider.id, &provider.api_url, &icon));
    assert!(!cache.exists());

    // 提交时供应商仍存在但 apiUrl 不匹配也不写
    let other = store
        .insert_provider("B".to_owned(), "https://b.example/api".to_owned(), None)
        .unwrap();
    assert!(!store.commit_icon(&other.id, "https://other.example/api", &icon));
    assert!(!icons::icon_cache_path(&store.icons_dir(), &other.id)
        .unwrap()
        .exists());
    // 非法图标数据被拒绝
    assert!(!store.commit_icon(&other.id, &other.api_url, "data:image/svg+xml;base64,PHN2Zz4="));
    assert!(store.commit_icon(&other.id, &other.api_url, &icon));
}

#[test]
fn concurrent_removal_and_icon_commits_leave_no_cache_or_provider() {
    let (_dir, store) = test_store();
    let provider = store
        .insert_provider("A".to_owned(), "https://a.example/api".to_owned(), None)
        .unwrap();
    let icon = png_data_url();
    let cache = icons::icon_cache_path(&store.icons_dir(), &provider.id).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let worker = {
        let store = store.clone();
        let id = provider.id.clone();
        let url = provider.api_url.clone();
        let icon = icon.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                store.commit_icon(&id, &url, &icon);
                std::thread::yield_now();
            }
        })
    };
    // 让提交线程先跑一会，再并发删除
    std::thread::sleep(Duration::from_millis(10));
    let remover = {
        let store = store.clone();
        let id = provider.id.clone();
        std::thread::spawn(move || store.remove(vec![id], &HashSet::new()))
    };
    remover.join().unwrap().unwrap();
    std::thread::sleep(Duration::from_millis(10));
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap();
    // 删除返回后，即使提交线程继续运行到停止，也不会复活缓存
    assert!(!cache.exists());
    assert!(store.find_unlocked(&provider.id).unwrap().is_none());
    assert!(store.list_unlocked().unwrap().iter().all(|p| p.id != provider.id));
}

#[test]
fn concurrent_removes_of_same_ids_are_serialized_and_idempotent() {
    let (_dir, store) = test_store();
    let a = store
        .insert_provider("A".to_owned(), "https://a.example/api".to_owned(), None)
        .unwrap();
    let b = store
        .insert_provider("B".to_owned(), "https://b.example/api".to_owned(), None)
        .unwrap();
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let store = store.clone();
            let ids = vec![a.id.clone(), b.id.clone(), a.id.clone()];
            std::thread::spawn(move || store.remove(ids, &HashSet::new()))
        })
        .collect();
    for handle in handles {
        handle.join().unwrap().unwrap();
    }
    assert_eq!(store.list_unlocked().unwrap().len(), 1);
}

#[test]
fn concurrent_adds_of_same_url_only_one_wins() {
    let (_dir, store) = test_store();
    let handles: Vec<_> = (0..6)
        .map(|index| {
            let store = store.clone();
            std::thread::spawn(move || {
                store.insert_provider(
                    format!("Provider {index}"),
                    "https://same.example/api".to_owned(),
                    None,
                )
            })
        })
        .collect();
    let mut ok = 0;
    let mut errors = 0;
    for handle in handles {
        match handle.join().unwrap() {
            Ok(_) => ok += 1,
            Err(_) => errors += 1,
        }
    }
    assert_eq!(ok, 1);
    assert_eq!(errors, 5);
    let providers = store.list_unlocked().unwrap();
    assert_eq!(providers.len(), 2);
    assert_eq!(providers[1].api_url, "https://same.example/api");
    let reloaded = Store::new(store.root.clone());
    assert_eq!(reloaded.list_unlocked().unwrap().len(), 2);
}

// | 图标安全与发现 |

#[test]
fn icon_data_url_only_accepts_bounded_raster_images() {
    assert_eq!(icons::sniff_image_mime(PNG_BYTES), Some("image/png"));
    assert_eq!(
        icons::sniff_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]),
        Some("image/jpeg")
    );
    assert_eq!(icons::sniff_image_mime(b"GIF89a...."), Some("image/gif"));
    assert_eq!(
        icons::sniff_image_mime(b"RIFF\0\0\0\0WEBPVP8 "),
        Some("image/webp")
    );
    assert_eq!(
        icons::sniff_image_mime(&[0x00, 0x00, 0x01, 0x00, 0x01]),
        Some("image/x-icon")
    );
    // SVG / HTML / 任意文本全部拒绝
    assert_eq!(icons::sniff_image_mime(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"), None);
    assert_eq!(icons::sniff_image_mime(b"<!DOCTYPE html><html></html>"), None);
    assert_eq!(icons::sniff_image_mime(b""), None);
    assert_eq!(icons::sniff_image_mime(b"\x89PNG"), None);

    let data = png_data_url();
    assert!(data.starts_with("data:image/png;base64,"));
    assert!(icons::validate_icon_data_url(&data));

    // MIME 与魔数不匹配 / 非允许 MIME / 非标准 Base64 一律拒绝
    assert!(!icons::validate_icon_data_url(&format!(
        "data:image/jpeg;base64,{}",
        STANDARD.encode(PNG_BYTES)
    )));
    assert!(!icons::validate_icon_data_url("data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="));
    assert!(!icons::validate_icon_data_url("data:image/png;base64,***"));
    assert!(!icons::validate_icon_data_url("https://example.com/favicon.ico"));
    assert!(!icons::validate_icon_data_url(""));
    assert!(!icons::validate_icon_data_url("data:text/html;base64,PGgxPmhpPC9oMT4="));

    // 超过大小上限的图片被拒绝
    let mut huge = PNG_BYTES.to_vec();
    huge.resize(icons::MAX_ICON_BYTES + 1, 0);
    assert!(icons::icon_data_url(&huge).is_none());
    let huge_data = format!("data:image/png;base64,{}", STANDARD.encode(&huge));
    assert!(!icons::validate_icon_data_url(&huge_data));
    // 恰好等于上限可以接受
    let mut limit = PNG_BYTES.to_vec();
    limit.resize(icons::MAX_ICON_BYTES, 0);
    let limit_data = icons::icon_data_url(&limit).unwrap();
    assert!(limit_data.len() <= icons::MAX_ICON_DATA_URL_LEN);
    assert!(icons::validate_icon_data_url(&limit_data));
}

#[test]
fn icon_discovery_prefers_icon_links_and_stays_on_the_https_origin() {
    let page = Url::parse("https://example.com/home/index.html").unwrap();
    let html = r#"
        <html><head>
        <link rel="apple-touch-icon" href="/apple.png">
        <link rel="shortcut icon" href="/shortcut.ico">
        <link rel="icon" type="image/png" href="https://example.com/fav.png" sizes="32x32">
        <link rel="icon" href="https://cdn.example.net/fav.png">
        <link rel="icon" href="http://example.com/insecure.png">
        <link rel="icon" href="//other.example.com/proto-relative.png">
        <link rel="icon" href="data:image/png;base64,AAAA">
        <link rel="icon" href="javascript:alert(1)">
        <link rel="stylesheet" href="/style.css">
        <link rel="mask-icon" href="/mask.svg">
        <LINK REL="ICON" HREF="/upper.png">
        <link rel="icon" href="/fav.png">
        <link rel="icon" href="https://example.com:8443/port.png">
        <link rel="icon" href="https://user:pass@example.com/cred.png">
        </head></html>
    "#;
    let links: Vec<String> = icons::discover_icon_links(html, &page)
        .into_iter()
        .map(|url| url.to_string())
        .collect();
    assert_eq!(
        links,
        vec![
            "https://example.com/shortcut.ico",
            "https://example.com/fav.png",
            "https://example.com/upper.png",
            "https://example.com/apple.png",
        ]
    );
}

#[test]
fn icon_link_parser_handles_quotes_non_ascii_and_malformed_markup() {
    let page = Url::parse("https://example.com/").unwrap();
    let html = r#"
        <link rel='icon' href='/single.png'>
        <link rel=icon href=/unquoted.png>
        <link rel="图标" href="/non-ascii.png">
        <link rel="icon" href="/b.png" data-label="中文">
        <link rel="icon"
        <link>
        <linkish rel="icon" href="/not-a-link.png">
        <link rel="icon" href="/trail.png"/>
    "#;
    let links: Vec<String> = icons::discover_icon_links(html, &page)
        .into_iter()
        .map(|url| url.to_string())
        .collect();
    assert_eq!(
        links,
        vec![
            "https://example.com/single.png",
            "https://example.com/unquoted.png",
            "https://example.com/b.png",
            "https://example.com/trail.png",
        ]
    );
    // 空页面 / 非 https 页面没有候选
    assert!(icons::discover_icon_links("", &page).is_empty());
    let http_page = Url::parse("http://example.com/").unwrap();
    assert!(icons::discover_icon_links(r#"<link rel="icon" href="/x.png">"#, &http_page).is_empty());
    // href 过长被忽略
    let long = format!(
        r#"<link rel="icon" href="/{}">"#,
        "a".repeat(icons::MAX_ICON_HREF_LEN)
    );
    assert!(icons::discover_icon_links(&long, &page).is_empty());
}

#[test]
fn icon_cache_respects_ttl_size_and_content_boundaries() {
    let (_dir, store) = test_store();
    let mut provider = store
        .insert_provider("A".to_owned(), "https://a.example/api".to_owned(), None)
        .unwrap();
    let icon = png_data_url();

    // 无缓存
    assert!(icons::read_cached_icon(&store.icons_dir(), &provider, 1_000).is_none());

    // 写入后立即读取为 fresh
    icons::write_cached_icon(&store.icons_dir(), &provider.id, &provider.api_url, &icon, 1_000)
        .unwrap();
    let cached = icons::read_cached_icon(&store.icons_dir(), &provider, 1_000).unwrap();
    assert_eq!(cached.data_url, icon);
    assert!(cached.fresh);
    let ttl = icons::ICON_CACHE_TTL.as_secs();
    assert!(icons::read_cached_icon(&store.icons_dir(), &provider, 1_000 + ttl).unwrap().fresh);
    let stale = icons::read_cached_icon(&store.icons_dir(), &provider, 1_001 + ttl).unwrap();
    assert!(!stale.fresh);
    assert_eq!(stale.data_url, icon);

    // 列表读取 stale 缓存仍然返回（离线兜底），并通过 commit 更新为 fresh
    provider.icon = Some(icon.clone());
    assert_eq!(store.find_unlocked(&provider.id).unwrap().unwrap().icon, Some(icon.clone()));
    assert!(store.commit_icon(&provider.id, &provider.api_url, &icon));
    let fresh_again = icons::read_cached_icon(&store.icons_dir(), &provider, now_secs()).unwrap();
    assert!(fresh_again.fresh);

    // apiUrl / providerId 不匹配或图标被篡改的缓存全部忽略
    let mut other = provider.clone();
    other.api_url = "https://evil.example/api".to_owned();
    assert!(icons::read_cached_icon(&store.icons_dir(), &other, now_secs()).is_none());
    let path = icons::icon_cache_path(&store.icons_dir(), &provider.id).unwrap();
    let tampered = serde_json::json!({
        "version": 1,
        "providerId": provider.id,
        "apiUrl": provider.api_url,
        "icon": "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
        "fetchedAt": now_secs(),
    });
    fs::write(&path, serde_json::to_vec(&tampered).unwrap()).unwrap();
    assert!(icons::read_cached_icon(&store.icons_dir(), &provider, now_secs()).is_none());
    provider.icon = None;
    assert!(store.find_unlocked(&provider.id).unwrap().unwrap().icon.is_none());

    // 非法 id 不产生路径（防目录穿越）
    assert!(icons::icon_cache_path(&store.icons_dir(), "../evil").is_none());
    assert!(icons::icon_cache_path(&store.icons_dir(), "UPPER").is_none());
    assert!(icons::icon_cache_path(&store.icons_dir(), "").is_none());
    // 写入非法图标被拒绝
    assert!(icons::write_cached_icon(
        &store.icons_dir(),
        &provider.id,
        &provider.api_url,
        "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
        1,
    )
    .is_err());
    // 超大缓存文件被忽略
    fs::write(&path, vec![b'x'; 400 * 1024]).unwrap();
    assert!(icons::read_cached_icon(&store.icons_dir(), &provider, now_secs()).is_none());
}

#[test]
fn builtin_icon_cache_is_shared_through_the_same_boundary() {
    let (_dir, store) = test_store();
    let icon = png_data_url();
    assert!(store.commit_icon(LITTLESKIN_ID, LITTLESKIN_API_URL, &icon));
    let builtin = &store.list_unlocked().unwrap()[0];
    assert_eq!(builtin.icon.as_deref(), Some(icon.as_str()));
    // 内置不可删除，图标清理不会影响它
    assert!(store.remove(vec![LITTLESKIN_ID.to_owned()], &HashSet::new()).is_err());
    assert!(icons::icon_cache_path(&store.icons_dir(), LITTLESKIN_ID)
        .unwrap()
        .exists());
    // 错误 API 地址的提交被拒绝
    assert!(!store.commit_icon(LITTLESKIN_ID, "https://evil.example/api", &icon));
}

// | Yggdrasil 响应解析 |

#[test]
fn parses_textures_property_and_normalizes_skin_model_to_app_names() {
    let base = serde_json::json!({
        "timestamp": 1,
        "profileId": "0123456789abcdef0123456789abcdef",
        "profileName": "Alex",
        "textures": {
            "SKIN": {
                "url": "https://textures.example.com/skin/abc",
                "metadata": { "model": "slim" }
            }
        }
    });
    let (url, model) = parse_textures_property(&textures_property(base).value).unwrap();
    assert_eq!(url, "https://textures.example.com/skin/abc");
    assert_eq!(model.as_deref(), Some("alex"));

    let default = serde_json::json!({
        "textures": { "SKIN": { "url": "https://textures.example.com/skin/def", "metadata": { "model": "default" } } }
    });
    let (_, model) = parse_textures_property(&textures_property(default).value).unwrap();
    assert_eq!(model.as_deref(), Some("steve"));

    // 未提供 metadata 或未知模型：皮肤保留，模型为 None（前端回退 steve）
    let plain = serde_json::json!({
        "textures": { "SKIN": { "url": "https://textures.example.com/skin/plain" } }
    });
    let (url, model) = parse_textures_property(&textures_property(plain).value).unwrap();
    assert_eq!(url, "https://textures.example.com/skin/plain");
    assert_eq!(model, None);

    // 不安全的皮肤 URL 被丢弃
    for bad in [
        "http://textures.example.com/skin.png",
        "javascript:alert(1)",
        "https://user:pass@textures.example.com/skin.png",
        "data:image/png;base64,AAAA",
        "",
    ] {
        let payload = serde_json::json!({ "textures": { "SKIN": { "url": bad } } });
        assert!(parse_textures_property(&textures_property(payload).value).is_none(), "{bad}");
    }
    // 缺少 SKIN / 非法 Base64 / 非法 JSON
    let cape_only = serde_json::json!({ "textures": { "CAPE": { "url": "https://example.com/cape.png" } } });
    assert!(parse_textures_property(&textures_property(cape_only).value).is_none());
    assert!(parse_textures_property("not base64 !!!").is_none());
    assert!(parse_textures_property(&STANDARD.encode("not json")).is_none());
}

#[test]
fn parses_profile_uuid_name_and_textures_without_failing_on_bad_skin() {
    let raw = RawProfile {
        id: "01234567-89AB-CDEF-0123-456789ABCDEF".to_owned(),
        name: "  Alex  ".to_owned(),
        properties: vec![
            RawProperty {
                name: "uploadableTextures".to_owned(),
                value: "skin".to_owned(),
            },
            textures_property(serde_json::json!({
                "textures": { "SKIN": { "url": "https://textures.example.com/s.png", "metadata": { "model": "slim" } } }
            })),
        ],
    };
    let profile = parse_profile(&raw).unwrap();
    assert_eq!(profile.uuid, "0123456789abcdef0123456789abcdef");
    assert_eq!(profile.name, "Alex");
    assert_eq!(profile.skin_url.as_deref(), Some("https://textures.example.com/s.png"));
    assert_eq!(profile.skin_model.as_deref(), Some("alex"));

    // textures 属性损坏时仍返回角色，只是没有皮肤元数据
    let broken = RawProfile {
        id: "0123456789abcdef0123456789abcdef".to_owned(),
        name: "Alex".to_owned(),
        properties: vec![RawProperty {
            name: "textures".to_owned(),
            value: "###".to_owned(),
        }],
    };
    let profile = parse_profile(&broken).unwrap();
    assert!(profile.skin_url.is_none());
    assert!(profile.skin_model.is_none());

    // 无效 UUID 或空/控制字符名称被拒绝
    for (id, name) in [
        ("not-a-uuid", "Alex"),
        ("0123456789abcdef0123456789abcdef", "   "),
        ("0123456789abcdef0123456789abcdef", "bad\nname"),
    ] {
        let raw = RawProfile {
            id: id.to_owned(),
            name: name.to_owned(),
            properties: vec![],
        };
        assert!(parse_profile(&raw).is_err());
    }
}

#[test]
fn build_profiles_puts_selected_first_dedupes_and_skips_invalid_available() {
    let uuid_a = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let uuid_b = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
    let available = vec![
        RawProfile { id: uuid_b.to_owned(), name: "Bob".to_owned(), properties: vec![] },
        RawProfile { id: "broken".to_owned(), name: "Broken".to_owned(), properties: vec![] },
        RawProfile { id: uuid_a.to_owned(), name: "Alice".to_owned(), properties: vec![] },
        RawProfile { id: uuid_b.to_owned(), name: "Bob Duplicate".to_owned(), properties: vec![] },
    ];
    let selected = RawProfile { id: uuid_b.to_owned(), name: "Bob".to_owned(), properties: vec![] };
    let profiles = build_profiles(available, Some(selected)).unwrap();
    assert_eq!(
        profiles.iter().map(|p| (p.uuid.as_str(), p.name.as_str())).collect::<Vec<_>>(),
        vec![
            ("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "Bob"),
            ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "Alice"),
        ]
    );

    // 只有 selectedProfile 也能返回角色
    let only_selected = build_profiles(
        vec![],
        Some(RawProfile { id: uuid_a.to_owned(), name: "Alice".to_owned(), properties: vec![] }),
    )
    .unwrap();
    assert_eq!(only_selected.len(), 1);

    // availableProfiles 中只有非法项时返回空列表
    let empty = build_profiles(
        vec![RawProfile { id: "bad".to_owned(), name: "X".to_owned(), properties: vec![] }],
        None,
    )
    .unwrap();
    assert!(empty.is_empty());

    // selectedProfile 非法直接报错
    assert!(build_profiles(
        vec![],
        Some(RawProfile { id: "bad".to_owned(), name: "X".to_owned(), properties: vec![] })
    )
    .is_err());
}

#[test]
fn uuid_normalization_accepts_dashed_and_undashed_forms() {
    let simple = "0123456789abcdef0123456789abcdef";
    assert_eq!(
        normalize_uuid("01234567-89AB-CDEF-0123-456789ABCDEF").unwrap(),
        simple
    );
    assert_eq!(normalize_uuid(simple).unwrap(), simple);
    assert!(normalize_uuid("").is_err());
    assert!(normalize_uuid("not-a-uuid").is_err());
}

// | 请求前校验与错误脱敏（不触网） |

#[tokio::test]
async fn auth_refresh_and_profile_paths_validate_before_network_and_never_leak_secrets() {
    let (_dir, store) = test_store();
    let http_provider = sample_provider("http://example.com/api");
    let https_provider = sample_provider("https://example.com/api");
    const PASSWORD: &str = "SECRET_PASSWORD_123";
    const ACCESS: &str = "SECRET_ACCESS_456";
    const CLIENT: &str = "SECRET_CLIENT_789";

    // store.add：输入非法 / 重复 URL 都在触网之前失败
    assert!(store.add("  ".to_owned(), "https://x.example/api".to_owned(), None).await.is_err());
    assert!(store.add("X".to_owned(), "http://x.example/api".to_owned(), None).await.is_err());
    store
        .insert_provider("A".to_owned(), "https://dup.example/api".to_owned(), None)
        .unwrap();
    let duplicate = store
        .add("B".to_owned(), "https://dup.example/api/".to_owned(), None)
        .await
        .unwrap_err()
        .to_string();
    assert!(duplicate.contains("已存在"));

    // authenticate：非 HTTPS 供应商 / 空输入立即失败且不含密码
    let error = authenticate(&http_provider, "user@example.com", PASSWORD)
        .await
        .unwrap_err()
        .to_string();
    assert!(!error.contains(PASSWORD));
    let error = authenticate(&https_provider, "   ", PASSWORD)
        .await
        .unwrap_err()
        .to_string();
    assert!(!error.contains(PASSWORD));
    let error = authenticate(&https_provider, "user@example.com", "")
        .await
        .unwrap_err()
        .to_string();
    assert!(!error.contains(PASSWORD));

    // refresh / refresh_with_name：非法地址、空 token、非法 UUID 均不含令牌
    for error in [
        refresh(&http_provider, ACCESS, CLIENT, "0123456789abcdef0123456789abcdef")
            .await
            .unwrap_err()
            .to_string(),
        refresh(&https_provider, " ", CLIENT, "0123456789abcdef0123456789abcdef")
            .await
            .unwrap_err()
            .to_string(),
        refresh(&https_provider, ACCESS, CLIENT, "not-a-uuid")
            .await
            .unwrap_err()
            .to_string(),
        refresh_with_name(&https_provider, ACCESS, CLIENT, "not-a-uuid", "Alex")
            .await
            .unwrap_err()
            .to_string(),
        refresh_with_name(&https_provider, "  ", CLIENT, "0123456789abcdef0123456789abcdef", "Alex")
            .await
            .unwrap_err()
            .to_string(),
    ] {
        assert!(!error.contains(ACCESS), "leaked access token: {error}");
        assert!(!error.contains(CLIENT), "leaked client token: {error}");
    }

    // invalidate / fetch_profile_metadata / prefetch_metadata
    for error in [
        invalidate(&http_provider, ACCESS, CLIENT).await.unwrap_err().to_string(),
        invalidate(&https_provider, "  ", CLIENT).await.unwrap_err().to_string(),
        fetch_profile_metadata(&https_provider, "not-a-uuid").await.unwrap_err().to_string(),
        fetch_profile_metadata(&http_provider, "0123456789abcdef0123456789abcdef")
            .await
            .unwrap_err()
            .to_string(),
        prefetch_metadata("http://example.com/api").await.unwrap_err().to_string(),
        prefetch_metadata("not a url").await.unwrap_err().to_string(),
    ] {
        assert!(!error.contains(ACCESS), "leaked access token: {error}");
        assert!(!error.contains(CLIENT), "leaked client token: {error}");
        assert!(!error.contains(PASSWORD), "leaked password: {error}");
    }
}

#[test]
fn error_mapping_only_uses_status_codes_not_response_bodies() {
    for status in [
        StatusCode::MOVED_PERMANENTLY,
        StatusCode::FOUND,
        StatusCode::BAD_REQUEST,
        StatusCode::UNAUTHORIZED,
        StatusCode::FORBIDDEN,
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::INTERNAL_SERVER_ERROR,
    ] {
        let auth = auth_error(status).to_string();
        let refresh = refresh_error(status).to_string();
        let profile = profile_error(status).to_string();
        let metadata = metadata_error(status).to_string();
        for message in [auth, refresh, profile, metadata] {
            assert!(!message.is_empty());
            // 映射只依赖状态码；不会出现响应体占位
            assert!(!message.contains("SECRET"));
        }
    }
    assert!(auth_error(StatusCode::FOUND).to_string().contains("重定向"));
    assert_eq!(
        refresh_error(StatusCode::UNAUTHORIZED).to_string(),
        "皮肤站登录已失效，请重新登录"
    );
    assert_eq!(
        auth_error(StatusCode::UNAUTHORIZED).to_string(),
        "账号或密码错误，或该账号已被皮肤站限制登录"
    );
}

#[test]
fn metadata_validation_requires_object_fields_and_known_keys() {
    let valid = serde_json::json!({
        "meta": {"serverName": "LittleSkin"},
        "skinDomains": ["littleskin.cn", ".littleskin.cn"],
        "signaturePublickey": "-----BEGIN PUBLIC KEY-----\n...\n-----END PUBLIC KEY-----"
    });
    assert!(validate_metadata_object(valid.as_object().unwrap()).is_ok());
    // 只有其中任一已知字段也可接受
    assert!(validate_metadata_object(serde_json::json!({"meta": {}}).as_object().unwrap()).is_ok());
    assert!(validate_metadata_object(serde_json::json!({"skinDomains": []}).as_object().unwrap()).is_ok());
    assert!(validate_metadata_object(serde_json::json!({"signaturePublickey": "k"}).as_object().unwrap()).is_ok());
    for invalid in [
        serde_json::json!({}),
        serde_json::json!({"meta": "not-an-object"}),
        serde_json::json!({"skinDomains": "littleskin.cn"}),
        serde_json::json!({"skinDomains": [1, 2]}),
        serde_json::json!({"signaturePublickey": 123}),
        serde_json::json!({"unrelated": true}),
    ] {
        assert!(
            validate_metadata_object(invalid.as_object().unwrap()).is_err(),
            "should reject {invalid}"
        );
    }
}
