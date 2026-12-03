# 随版目录、发布签名与恢复

在“设置 → 扩展”中查看随版条目、发布者、可用平台和所需能力。安装前可以取消。新安装的扩展默认停用。已有扩展的手动更新沿用启停状态，并列出本次增加的权限与可执行贡献。确认更新后，新增的文档权限仍需在当前工作区的权限面板授权。

仓库自带一个签名示例目录，界面标记为“随版示例目录”。正式发行可在构建期间注入独立目录与信任根。验证过程在本机执行，不依赖市场服务。

## 签名与构建

使用 Ed25519。发布者签名覆盖域分隔符 `mica-package-v1\0` 和完整 UTF-8 `.micaext` 文件的 SHA-256 小写十六进制字符串。目录签名覆盖域分隔符 `mica-catalog-v1\0` 和索引信封中 `payload` 字段的原始 UTF-8 字节。示例中的 `\0` 表示单个零字节。目录条目绑定发布者标识、发布公钥和已签名的包。目录方须在签入条目前核验发布者身份与公钥。

发布者在离线签名机执行第一条命令，向目录维护者交付生成的 JSON。维护者在自己的签名机确认来源、验证扩展内容后签出随版索引。

```sh
node scripts/sign-plugin-catalog.mjs package /secure/publisher.pem example.publisher sample.micaext publisher-release.json
node scripts/sign-plugin-catalog.mjs index /secure/catalog.pem curated.json publisher-release.json
node scripts/sign-plugin-catalog.mjs public /secure/catalog.pem
```

密钥文件为 Ed25519 PKCS#8 PEM。最后一条命令只输出原始 32 字节公钥的标准 Base64。构建参数为绝对目录文件路径 `MICA_PLUGIN_CATALOG_FILE` 和独立可信渠道传递的 `MICA_PLUGIN_CATALOG_PUBLIC_KEY`。两项必须同时设置，缺失一项会中止构建。两项均省略时使用示例目录。应用制品只嵌入签名目录和公钥。上述私钥保存在各自签名机，由维护者保管并备份。

## 更新与恢复

目录更新必须保持相同包 ID、发布者和发布公钥，版本号按 SemVer 优先级提高。更换来源需要先卸载本地同名包。摘要错误、签名错误、拒绝新增能力、版本回退或确认期间其他窗口已经更新，注册表都保留原安装记录。

包、发布记录、已有授权与上一版在一个 SQLite 或 IndexedDB 事务中变更。每个包最多保留一个可回滚版本，受整库配额约束。手动回滚会重新核验旧包，保留当前启停选择。已撤销的授权会继续保持撤销。

设置中的“停用所有可执行扩展”会持久保存到本设备。Windows 客户端也可用 `mica-rust --disable-extensions` 启动恢复，打开设置卸载故障扩展。该启动参数优先于设置开关，移除参数并重新启动后可恢复执行。目录浏览、安装、更新和授权均来自用户操作。
