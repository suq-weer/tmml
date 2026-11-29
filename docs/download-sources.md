# 下载源与中国镜像接入

## 调研结论

2026-11-23 对公开文档与少量只读 API 请求进行了核验。内置预设选择 BMCLAPI 与 MCIM；这不是可用性 SLA，也不表示所有接口、所有历史版本均已验证。

| 生态 | 中国镜像预设 | 可接入 API / 文件路径 |
| --- | --- | --- |
| Minecraft | BMCLAPI | `/mc/game/version_manifest_v2.json`；版本 JSON / 客户端使用 Mojang 元数据返回的路径；资源 `/assets/{hash前两位}/{hash}`；库 `/maven/...` |
| Fabric | BMCLAPI | `/fabric-meta/v2/versions/loader/{mc}`、`/fabric-meta/v2/versions/loader/{mc}/{loader}`；Fabric Maven `/maven/...` |
| NeoForge | BMCLAPI | `/neoforge/list/{mc}`；`/neoforge/version/{version}/download/{file}`；制品 `/maven/net/neoforged/...` |
| Modrinth | MCIM | `/modrinth/v2/search`、`/project/{id}`、`/project/{id}/version`、`/version/{id}`；文件 `/data/...` |
| CurseForge | MCIM | `/curseforge/v1/mods/search`、`/mods/{projectId}`、`/mods/{projectId}/files`、`/mods/{projectId}/files/{fileId}`；支持的 CDN 文件 `/files/...` |

表中 Modrinth / CurseForge 的简写路径均接在各自 API 前缀之后。

- BMCLAPI 根地址：`https://bmclapi2.bangbang93.com`
- MCIM 根地址：`https://mod.mcimirror.top`
- 旧 MCBBS 下载域名在本次环境中出现 TLS 连接失败，未加入预设。不能由一次失败推断其永久停运。

### 只读抽查结果

以下端点在调研时返回 HTTP 200，且有预期 JSON 顶层结构：

- BMCLAPI `/mc/game/version_manifest_v2.json`：`latest`、`versions`。
- BMCLAPI `/fabric-meta/v2/versions/loader/1.21.1`：Fabric loader 数组。
- BMCLAPI `/neoforge/list/1.21.1`、`/neoforge/list/1.20.1`：镜像专用版本数组。
- MCIM `/modrinth/v2/search?limit=1`：`hits`、`offset`、`limit`、`total_hits`。
- MCIM `/curseforge/v1/mods/search?gameId=432&pageSize=1`：`data`、`pagination`，该请求未携带 CurseForge key。

NeoForge 镜像列表并不兼容官方 Maven 列表 JSON。1.20.1 的 `version` 可能为 `47.1.5`，而安装所需的 `rawVersion` 为 `1.20.1-47.1.5`，不可直接当作现代 NeoForge 版本处理。

## 设置与兼容协议

在「设置 → 下载」中，五个生态分别选择网络来源：

- Minecraft、Fabric、NeoForge：官方 / BMCLAPI / 自定义 BMCLAPI 兼容源。
- Modrinth、CurseForge：官方 / MCIM / 自定义 MCIM 兼容源。
- 自定义地址填写服务根地址，不是具体搜索或下载端点。
- 镜像失败后是否回退官方可单独设置；回退会访问官方服务，不是离线模式。
- 新配置默认官方。旧 `mirrorUrl` 仅迁移到 Minecraft，不自动影响其它生态。
- 内容页面的「查询源」表示 Modrinth / CurseForge 平台；设置中的「下载源」表示访问该平台时使用的网络服务，两者互不替代。
- JDK 下载不由这组配置控制。

自定义 URL 仅支持 HTTP(S)，不能包含账号密码、查询串或 fragment。HTTP 地址无传输加密，建议使用 HTTPS。这里的「自定义」不意味着兼容任意代理协议。

## URL 路由边界

只对已知官方主机按生态映射；第三方 Maven、整合包内未知主机链接保持原址。不能对所有包含 `minecraft` 或 `forge` 的域名做字符串替换。

- `meta.fabricmc.net` → BMCLAPI `/fabric-meta`。
- `maven.fabricmc.net`、`libraries.minecraft.net` → BMCLAPI `/maven`。
- `maven.neoforged.net/releases/...` → BMCLAPI `/maven/...`。
- `api.modrinth.com` → MCIM `/modrinth`；`cdn.modrinth.com` → MCIM 根地址。
- `api.curseforge.com` → MCIM `/curseforge`；`edge.forgecdn.net` → MCIM 根地址。
- **`mediafilez.forgecdn.net` 保持原址**，遵循 MCIM 的明确要求。

请求路径和必要查询参数必须保留。回退时不应混用不同来源的未校验分片；最终文件仍须遵循上游提供的哈希校验。

## CurseForge 官方 key

官方 API 需要自行申请的 API key，现已随构建内置（`src-tauri/src/secrets.rs`），默认无需配置；环境变量 `TMML_CURSEFORGE_API_KEY` 优先，可在不重新编译的情况下替换。没有可用 key 时界面显示原因，可改选无需该 key 的 MCIM。

不要把 key 写入共享项目配置、下载 URL 或日志。key 不属于 `MainConfig`，不通过配置广播发送至前端。仅官方 API 请求可以携带 key；镜像、CDN、自定义服务及跨域重定向不能收到它。

内置 key 会出现在发布二进制中，无法做到保密；仓库若公开，源码同样会暴露该 key。请按 Overwolf 的第三方 API 条款控制配额，必要时改用自有 key。

平台没有返回可下载 URL 时，启动器不能自行拼接 CDN 地址绕过分发限制。必需依赖或必需整合包文件无法获取时，应停止并说明原因，而不是生成缺失必需内容却显示成功的实例。

## 整合包支持边界

- Modrinth `.mrpack`：读取 `modrinth.index.json`。
- CurseForge ZIP：读取 `manifest.json`，按 `projectID` / `fileID` 查询平台文件。
- 选择整合包版本时只请求平台 API，读取该版本的 Minecraft 版本与加载器类型，不下载归档；元数据缺失或存在歧义时明确报错。
- 正式安装才下载归档并按包内清单确定精确加载器版本，校验与 API 识别的环境一致，不用最新加载器替代整合包依赖。
- 当前项目支持 Fabric、NeoForge；需要 Forge、Quilt 等加载器的包不能自动安装，应在创建前明确拒绝。
- overrides 必须限制在实例目录内；不执行整合包内脚本。

## MCIM 接入要求与缓存限制

**发布或启用面向用户的 MCIM 接入前，维护者需要完成登记。** 本次代码变更不会代替维护者发 GitHub 留言，也不代表已获批准。

1. 按 [接入登记指南](https://www.mcimirror.top/guide/rules/register)，在 [启动器信息议题](https://github.com/mcmod-info-mirror/mcim-rust-api/issues/12) 提交启动器名称和实际 User-Agent。
2. 使用稳定名称与随发布更新的版本号组成 UA，不使用空 UA 或 HTTP 库默认 UA。
3. 这是客户端直连接入，不提供对镜像的二次封装转发服务。遵守服务政策、上游版权及作者分发选择，控制并发/重试，不压测。
4. 缓存可能滞后。`sync_at` 表示缓存内容更新时刻，`checked_at` 表示最近比对时刻；文档没有承诺统一固定 TTL。
5. 缺缓存可能返回 404 并触发异步补抓，不应高频循环重试。可等待同步、查看状态或按设置回退官方。
6. 通过 API 获取内容不一定为作者贡献收益；可通过官方页面支持作者。

## 资料来源

- [BMCLAPI 文档](https://bmclapidoc.bangbang93.com/)
- [MCIM 接入说明](https://www.mcimirror.top/guide/start/getting-started)
- [MCIM API 目录](https://www.mcimirror.top/docs)
- [MCIM CurseForge 注意事项](https://www.mcimirror.top/guide/platform/curseforge)
- [MCIM 缓存时效](https://www.mcimirror.top/guide/semantics/freshness)
- [MCIM 登记要求](https://www.mcimirror.top/guide/rules/register)
- [MCIM 使用政策](https://www.mcimirror.top/guide/rules/policy)
