# 容灾/演练机器(阿里云)

**职责到「一台能 ssh 进去的机器」为止。** 装 Docker、起 Traefik、灌数据全部与云无关 ——
那才是跨云能力真正的来源(`docs/ops/dr-plan.md` §7.2)。要换腾讯云/GCP:复制本目录、
换 provider 与 resource,`docs/ops/dr-drill.md` 第 1 步之后一个字都不用改。

## 为什么是 OpenTofu 不是 Terraform

只有一条是决定性的:**state 加密**(1.7 起,用你自己的密钥,在写进 backend 之前)。
真容灾时 state 要放对象存储、和备份同一个桶,而只要哪天往变量里塞了口令,Terraform
会明文写进 state。许可证与切换成本都只是加分项 —— 详见 `docs/ops/dr-plan.md` §7.2.1。

## 快速开始(照抄这一段就够)

```powershell
# 1) 装工具(各装一次)
winget install --id=OpenTofu.Tofu -e

# 2) 凭据 —— setx 写进用户环境变量,设一次就好
setx ALICLOUD_ACCESS_KEY "你的AK"
setx ALICLOUD_SECRET_KEY "你的SK"
```

⚠️ **`setx` 只对新开的终端生效**,当前这个窗口读不到。**关掉,重开一个**,再继续:

```bash
# 3) 公钥 —— 没有就现建一把(一路回车即可)
ssh-keygen -t ed25519 -C "mica-dr"
ls ~/.ssh/id_ed25519.pub

# 4) 建机器
cd dr/aliyun && tofu init && tofu plan     # 先看一眼再花钱
tofu apply                                  # 输入 yes
tofu output                                 # public_ip / ssh / chosen
```

> ⚠️ 本机**先敲 `pwsh`** 进 PowerShell 7:Windows PowerShell 5.1 和 cmd 都不认 `&&`
> (报「不是此版本中的有效语句分隔符」)。`winget` 装的 pwsh 在 Store 路径下,所以
> 新终端默认起的可能仍是 5.1。

拿到 IP 后回 [`docs/ops/dr-drill.md`](../../docs/ops/dr-drill.md),从**第 1 步(DNS)** 继续。

**演练完当天**:`tofu destroy`。

> `tofu plan` 那一刻会同时回答两件事:AK 权限够不够,以及 **Ubuntu 26.04 在该地域
> 到底有没有** —— 后者是这份配置里唯一没法离线验证的假设,`precondition` 会在那时
> 给出可操作的报错。

下面是同一件事的展开:每个选择为什么这么定、凭据还能放哪、要不要设 root 密码。

## 用之前

```bash
# 1) 装 OpenTofu(Windows)
winget install --id=OpenTofu.Tofu -e

# 2) 凭据 —— 见下一节「凭据放哪」

# 3) 公钥必须在创建实例时注入 —— 事后补不了(进不去机器,ansible 也连不上)
ls ~/.ssh/id_rsa.pub    # 没有就 ssh-keygen -t ed25519
```

## 凭据放哪

**环境变量,本地和 CI 用同一套机制。**

```powershell
# Windows,设一次,新开的终端才生效
setx ALICLOUD_ACCESS_KEY "..."
setx ALICLOUD_SECRET_KEY "..."
```

```bash
# Linux/macOS 或临时用
export ALICLOUD_ACCESS_KEY=... ALICLOUD_SECRET_KEY=...
```

**为什么不是凭据文件**(`~/.aliyun/config.json` + `profile`,provider 也支持):
CI 里没法干净地放一个文件,所以 Action 必然用环境变量 —— 本地再用文件,就是**同一个
事实两套机制**。今天已经为这个形状付过两次代价(`MICA_TOKEN`/`MICA_PAT`、
`S3_*`/`RUSTFS_S3_*`,见 `dr-plan` §8),不必再埋一颗。

`profile` / `shared_credentials_file` 两个变量仍然留着 —— 你若已经有 aliyun CLI 的
profile,填上就能用。但**默认路径是环境变量**。

**不要**写进 `.tf`(会被提交),**也不要**写进 `.tfvars` —— 它虽在 `.gitignore` 里,
但就躺在仓库目录下,一次 `git add -f` 或换机复制目录就泄了。**别指望 gitignore 保护
密钥**。

**给 DR 单开一个 RAM 用户**,权限只给 **ECS + VPC**:改 DNS 是手工的,不需要 DNS 权限;
读备份是在**新机器上**用密码库里那对只读 OSS key,和这把无关。这样万一它泄了,
最大损害是有人在你账号里开关机器,而不是读走全部数据。

### 将来的 GitHub Action 长这样(现在写清楚,到时照抄)

> 曾有过一条自动演练工作流,2027-01-01 随旧备份链路删除(`docs/ops/dr-plan.md` §12)。
> 下面是重新自动化「建机器」这一段时的参考。

```yaml
      - uses: opentofu/setup-opentofu@v1
      - run: tofu init && tofu apply -auto-approve
        working-directory: dr/aliyun
        env:
          ALICLOUD_ACCESS_KEY: ${{ secrets.ALICLOUD_ACCESS_KEY }}
          ALICLOUD_SECRET_KEY: ${{ secrets.ALICLOUD_SECRET_KEY }}
          # runner 上没有 ~/.ssh/ —— 传公钥**内容**,不是路径:
          TF_VAR_public_key: ${{ secrets.DR_SSH_PUBLIC_KEY }}
          # state 必须放对象存储(runner 是一次性的),并开加密:
          TF_ENCRYPTION: ${{ secrets.TF_ENCRYPTION }}
```

**Action 跑完,你怎么 ssh 进去?** 两件事必须由 workflow 负责,否则机器建出来了你也
够不着:

```yaml
      # ① 把 IP 送到你看得见的地方。runner 里的 `tofu output` 你看不到,
      #    写进 job summary 才行(公网 IP 不是秘密,不必藏)。
      - name: Where it is
        working-directory: dr/aliyun
        run: |
          ip=$(tofu output -raw public_ip)
          echo "### 恢复机已就绪" >> $GITHUB_STEP_SUMMARY
          echo '```' >> $GITHUB_STEP_SUMMARY
          echo "ssh root@$ip" >> $GITHUB_STEP_SUMMARY
          echo '```' >> $GITHUB_STEP_SUMMARY
```

然后**在你自己的机器上**执行那条 `ssh root@<ip>` —— 用的是你本地的私钥,CI 从头到尾
没碰过它。能进去的前提只有一个:`DR_SSH_PUBLIC_KEY` 里那把公钥,对应的私钥在你手上。

② **state 必须放对象存储**(见文件顶部注释里的 `backend "oss"`)。runner 是一次性的,
本地 state 随 job 一起消失 —— 那样机器会变成 tofu 再也管不到的孤儿,只能去控制台手删,
`tofu destroy` 也无从谈起。这一条不是优化,是这套东西能不能收尾的前提。

之后要删:再跑一次带 `destroy` 输入的 workflow,或者在本地配好同一个 backend 后
`tofu destroy` —— 两条路操作的是同一份 state。

**公钥进 CI,私钥怎么办?** 这是这套东西真正的要害:

- 公钥本身不是秘密(它就是拿来公开的),放 repository variable 或 secret 都行。
- **私钥永远不进 CI。** Action 只负责把机器建出来 —— 之后能 ssh 进去的,是持有私钥
  的人,也就是你。
- ⚠️ **所以这把私钥是一份容灾凭据**,和 `secret.key`、`restic.pass` 同级:只存在某台笔记本
  上的私钥,在那台笔记本也没了的时候等于没有。**放进密码管理器。**

要"CI 建完机器自己接着装"的话,那需要私钥进 runner —— 但那意味着**一把能登进生产
恢复机的私钥常驻在 CI**。当前不做:provisioning 之后的步骤还是手工走(`dr-drill.md`),
等那一层真要自动化时再单独决定这个取舍。

**不需要装 aliyun CLI** —— provider 直接读这两个环境变量。CLI 只是临时查东西时顺手
(列镜像、查规格),不在关键路径上。

## 设 root 密码(可选,但建议)

```hcl
# terraform.tfvars —— 注意下面那段警告,别就这么放着
root_password = "改成你自己的"
```

**为什么值得设**:ssh 进不去时还剩一条路 —— 控制台 VNC。而容灾场景里「ssh 进不去」
恰恰是常态:安全组填错、网络没通、sshd 没起来。**密钥登录救不了这些,因为它们都发生在
ssh 之前。**

**代价**:密码会**明文写进 state 文件**。所以设了密码就要把 state 加密打开 ——
这正是选 OpenTofu 而不是 Terraform 的那条理由(`dr-plan` §7.2.1),现在轮到它兑现。

OpenTofu 支持用 `TF_ENCRYPTION` 环境变量配置加密(**已实测**:给它一段非法 HCL,
`tofu show` 会当场报解析错,证明它确实被读取),所以不必改任何 `.tf`:

```bash
export TF_ENCRYPTION='
key_provider "pbkdf2" "main" {
  passphrase = "一段足够长的口令,放进你的密码管理器"
}
method "aes_gcm" "main" {
  keys = key_provider.pbkdf2.main
}
state {
  method = method.aes_gcm.main
}
'
tofu apply
```

⚠️ **口令丢了 = state 打不开 = tofu 再也管不了这些资源**(机器还在跑,但你只能去控制台
手动删)。所以它和 `restic.pass` 一样,归宿是密码管理器,不是这台机器。

不想折腾加密就**别设密码** —— 只用密钥登录,state 里就没有任何秘密。演练机尤其可以
这样:反正它当天就删。

## 跑

```bash
cd dr/aliyun
tofu init
tofu plan                 # 先看一眼再花钱 —— 这正是选它的理由之一
tofu apply                # 输入 yes
tofu output                # public_ip / ssh / chosen
```

`chosen` 里是云**实际**给的可用区、规格、镜像 —— 抄进 `docs/ops/dr-drill.md` 第 0 步的
「实际」栏,那张表就是下次的输入。

拿到 IP 之后回 `docs/ops/dr-drill.md`,从**第 1 步(DNS)** 继续手工走。

## 用完(当天做)

```bash
tofu destroy
```

公网 IP 是随实例分配的(`internet_max_bandwidth_out > 0`),不是独立 EIP ——
所以 destroy 会一并收走。**独立 EIP 正是「只删实例、IP 还在计费」那种尾巴的来源**,
这里刻意没用它。

## 默认值与它们的来历

| 变量 | 默认 | 为什么 |
| --- | --- | --- |
| `region` | `cn-shenzhen` | 必须与备份桶同地域,跨域拉 1.5 GB 又慢又要流量费 |
| `cpu_core_count` / `memory_size` | 2 / 4 | 生产实测 2 核 3.5 GiB |
| `image_name_regex` | `^ubuntu_26_04_x64.*` | 26.04 LTS。改这里换版本(如 `^ubuntu_24_04_x64.*`);**不写死 image id** —— 同一版本在不同地域是不同的 id |
| `system_disk_size` | 40 | docker 镜像 ~4G + 恢复的数据 ~1.5G(postgres 439MB + rustfs 1.01GB)+ 中途那份 634MB 明文 dump |
| `root_password` | 空 | 不设 = 仅密钥登录,state 里没有秘密。设了要连带打开 state 加密 |
| `ssh_cidr` | `0.0.0.0/0` | 演练顺手。**真恢复时收窄到你的出口 IP** —— 那台机器上会有一份完整的生产数据 |

规格、镜像、可用区都走 data source 现查,不写死 id:型号会随时间和可用区变,写死的
那份在 apply 那一刻才报错,而容灾时没有调试的余裕。匹配不到会在 **plan** 阶段就说明
原因(`precondition`),不会拿一个空值去 apply。

## 已验证到哪一步

`tofu init` / `validate` / `fmt` 在本机跑过(2026-08-29,OpenTofu 1.12.5,
provider 1.240+)。**`plan` 与 `apply` 没跑过** —— 它们要真凭据,而那是你执行演练
那一刻的事。schema 与真实可用性以 `tofu plan` 为准。
