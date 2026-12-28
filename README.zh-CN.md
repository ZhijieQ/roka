<p align="center"><img src="guide/figures/hero.zh.svg" alt="Roka：你只写业务，后端其余的已经在那里了。" width="100%"></p>

<div align="center">

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
![Rust 1.100+](https://img.shields.io/badge/Rust-1.100%2B-orange.svg)
![PostgreSQL 16+](https://img.shields.io/badge/PostgreSQL-16%2B-336791.svg)

[English](README.md) | 简体中文

</div>

## Roka 是什么

Roka 是用 Rust 写的后端框架，站在 PostgreSQL 上，什么系统都能用它写。你只要说清：有哪些数据、能对数据做什么、谁能做。登录、权限、操作记录、文件、实时更新、后台任务、Webhook 这些，框架做一次，所有系统都有，而且从第一天起就是配在一起的。

- **默认就安全**：接口没写谁能用，编译不过；一条数据谁看得到，不管从哪里读都由同一条规则决定。
- **没有做一半的事**：改动、操作记录、任务、回答是一个事务。同一个请求带同一个键发两次，只做一次。
- **只要装一样东西**：PostgreSQL。队列、缓存、身份服务，想要时才加。
- **一件事一种写法**：要选的少，要学的少，到处的代码都一个样子。
- **写错了早知道**：编译时、启动时或测试时就说，说清在哪、缺什么。

![一个程序，一个数据库](guide/figures/overview.zh.svg)

## 它能做什么

### 接口

地址、给谁用、谁来做，写这三样，其余的都跟着有。 [怎样写](guide/interface.md#a-route)

![接口](guide/figures/route.zh.svg)

### 一个请求怎样走

改动、操作记录、引出的任务和回答，在同一个事务里提交。多快、同时几个，一开始就有限制。 [怎样写](guide/calling.md)

![一个请求怎样走](guide/figures/request.zh.svg)

### 同一个请求发了两次

`POST` 与 `PATCH` 带一个 `Idempotency-Key`。回答和改动存在同一个事务里，留一天。 [怎样写](guide/calling.md)

![同一个请求发了两次](guide/figures/twice.zh.svg)

### 谁看得到什么

在数据那里用 Rust 写一次，怎么读都照它变成 SQL。 [怎样写](guide/data.md#rules)

![谁看得到什么](guide/figures/rule.zh.svg)

### 权限

角色是数据，不是代码：管理员在系统跑着时就能改。也可以让整个系统一段时间内只许看，或者关掉某几个模块。 [怎样写](guide/rights.md)

![权限](guide/figures/grants.zh.svg)

### 账号与登录

密码和通行密钥一开始就有，别的设好了才有；短信要自己接一家能发的。登录页面由你自己画。 [怎样写](guide/accounts.md)

![账号与登录](guide/figures/signin.zh.svg)

### 实时更新

页面经一条 WebSocket（开着多少都是这一条）再拿到一份完整的新回答；不再有权看时就停。还有谁开着同一条数据、停在哪个字段，每种数据都现成就有。 [怎样写](guide/live.md)

![实时更新](guide/figures/live.zh.svg)

### 操作记录

谁、怎样来的、凭哪条授权、每个字段改前改后；被拒绝的也记，包括谁去要了不归他看的数据。标成秘密的只说改过了；加密存的只看得出填上或清空。管理员选了要核对的那几种，有人绕过程序改了、删了、加了，查得出来，也说得出是哪一行。 [怎样写](guide/traces.md)

![操作记录](guide/figures/history.zh.svg)

### 回收站

删掉的整份放在这里，拿回来时明细、附件、分享都在。原来的表里一点不留，列表和报表都不用把它排除。 [怎样写](guide/bin.md)

![回收站](guide/figures/bin.zh.svg)

### 文件

放在文件夹或桶里，看得到那条数据的人才看得到它的文件。旁边装一个 ClamAV，人传上来的没查过，谁也拿不到。 [怎样写](guide/files.md)

![文件](guide/figures/files.zh.svg)

### 后台任务

任务、成批的活、到点的事，都和它们的数据一起放在 PostgreSQL 里。 [怎样写](guide/tasks.md)

![后台任务](guide/figures/tasks.zh.svg)

### 别的系统与 AI 助手

每次调别的系统，都写明能不能重发；不能的，绝不自己再发。给助手的工具，就是你标出来的那几条接口。Kafka、RabbitMQ、共用的 Redis 和这些工具都是 Cargo 特性，要用时才编进去。 [怎样写](guide/outside.md)

![别的系统与 AI 助手](guide/figures/outside.zh.svg)

### GraphQL 与 gRPC

用 [GraphQL](guide/graphql.md)，一次问好几条接口，每条只要要的几栏，从订单问到店、再问到店里的商品；只能问，不能改，问得太多的不碰数据库就拒绝。用 [gRPC](guide/grpc.md)，别人的程序拿一份 `.proto` 生成客户端，就能调收发 JSON 的那些接口：这一份由一条命令从你的接口写出来，编号也由它守住；调用方肯等多久，数据库也知道。两样都是 Cargo 特性，要用时才编进去。

![GraphQL 与 gRPC](guide/figures/ways.zh.svg)

### 公司已经有的

公司的[名单](guide/directory.md)说现在有哪些人，由对方送来，或自己去取；加谁、停谁，由你写。公司别的系统可以[用这里的账号登录](guide/provider.md)。公司别的[数据库](guide/sources.md)可以列出来看，你说了能改的才改；没有跨两个库的事务。

![公司已经有的](guide/figures/firm.zh.svg)

### 旧数据

一种数据怎样算办完了、过多少天往下挪，由你说。天天用的表一直不大。压起来的，自己写的 SQL 查不到，列表和 `find` 查得到。 [怎样写](guide/warm.md)

![旧数据](guide/figures/old.zh.svg)

### 出了问题

管系统的人会收到：哪里不对、有什么影响、先做什么。报平安是防程序自己停了，那时它说不了话。 [怎样写](guide/watch.md)

![出了问题](guide/figures/watch.zh.svg)

### 试用的系统

拿来演示、教人、测试。邮件、Webhook、消息、对接的每一家，各自选模拟还是真的；对方会怎么答，由你写。 [怎样写](guide/develop.md)

![试用的系统](guide/figures/trying.zh.svg)

### 多开几个实例

大家都要知道的放在库里；系统设置、角色、地点这些各自留在内存里的，一改，下一个请求就照新的算。文件这时要放进桶里。每台机器干什么，在一处看得到，跑着的时候就能改。起来很慢的程序，例如一个模型、一个转换程序，可以[一直开在旁边](guide/beside.md)：有活才开，停了重新起，没活就关。 [怎样写](guide/instances.md)

![多开几个实例](guide/figures/instances.zh.svg)

### 换一个新版本

先起新的，等它好了，让前面的代理把请求转给它，再叫旧的交班。两个版本能不能同时在，换以前就问得到。 [怎样做](guide/instances.md#one-after-another)

![换一个新版本](guide/figures/handover.zh.svg)

### 写错了

跑一下 `check`：部署参数、接口、表，哪里对不上，一类一类说全。 [怎样写](guide/README.md#what-says-that-something-is-written-wrongly)

![写错了](guide/figures/early.zh.svg)

## 几分钟跑起来

写一个记事的系统，每人只看得到自己的。要有 Rust 1.100 或更新，数据库用 Docker 起。

**1. 开个头**

```sh
cargo new notes && cd notes && mkdir migrations files
curl -sfO https://raw.githubusercontent.com/ZhijieQ/roka/main/Cargo.lock   # the versions Roka is tested with
docker run -d --name notes-db -e POSTGRES_PASSWORD=dev -p 5432:5432 postgres:18
```

**2. 写四个文件**

`Cargo.toml`

```toml
[package]
name = "notes"
version = "0.1.0"
edition = "2024"

[dependencies]
roka = { git = "https://github.com/ZhijieQ/roka" }
serde = { version = "1", features = ["derive"] }

[build-dependencies]
roka-build = { git = "https://github.com/ZhijieQ/roka" }
```

`build.rs`，有它 Cargo 才看得见新加的迁移

```rust
fn main() {
    roka_build::embeds(["migrations"]);
}
```

`migrations/20260105090000_notes.sql`

```sql
CREATE SCHEMA notes;

CREATE TABLE notes.notes (
  id         uuid PRIMARY KEY,
  owner_id   uuid NOT NULL REFERENCES roka_accounts.account,
  text       text NOT NULL,
  done       boolean NOT NULL,
  written_at timestamptz NOT NULL
);
CREATE INDEX notes_owner ON notes.notes (owner_id, id);
```

`src/main.rs`

```rust
use roka::prelude::*;

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Note {
    id: Id<Note>,
    owner_id: Id<Account>,
    text: String,
    done: bool,
    written_at: Timestamp,
}

impl Resource for Note {
    const NAME: &'static str = "note";
    const TABLE: &'static str = "notes.notes";

    /// Everybody sees their own. One, a list, a count, an export: all go by this line.
    fn visible() -> Rule<Self> {
        owned()
    }
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Note::owner_id.into())
    }
}

#[derive(Deserialize, Schema)]
struct Write {
    #[check(length = 1..=500)]
    text: String,
}

async fn write(tx: Tx, Json(input): Json<Write>) -> Result<Created<Note>> {
    let note = Note {
        id: tx.new_id(),
        owner_id: tx.account()?,
        text: input.text,
        done: false,
        written_at: tx.now(),
    };
    tx.insert(&note).await?;
    Ok(Created(note))
}

async fn finish(tx: Tx, Path(id): Path<Id<Note>>) -> Result<Json<Note>> {
    let mut note = tx.lock(id, owned()).await?;
    check(!note.done, "done_already")?;
    note.done = true;
    tx.save(&mut note).await?;
    Ok(Json(note))
}

fn main() -> std::process::ExitCode {
    let notes = Module::new("notes").resource::<Note>().routes([
        list("/api/notes", SIGNED_IN, Listing::<Note>::new()),
        post("/api/notes", SIGNED_IN, write),
        post("/api/notes/{id}/finish", SIGNED_IN, finish).refuses(&["done_already"]),
    ]);
    App::new("notes", env!("CARGO_PKG_VERSION"))
        .migrations(migrations!("migrations"))
        .module(notes)
        .run()
}
```

**3. 跑起来**

```sh
cargo run -- env > .env          # every setting, explained, with new keys
echo 'APP_DATABASE_URL_ADMIN=postgres://postgres:dev@127.0.0.1:5432/postgres' >> .env
cargo run -- prepare             # makes the login and the database
cargo run -- migrate
echo 'a long password' | cargo run -- admin ann@example.com
cargo run -- serve
```

**4. 另开一个终端，问它**。登录那条只给 Cookie，没有回答。

```sh
api=http://localhost:8080/api json='Content-Type: application/json'

curl -c jar $api/auth/login -H "$json" -H 'Idempotency-Key: k1' -d '{"login":"ann@example.com","password":"a long password"}'
curl -b jar $api/notes -H "$json" -H 'Idempotency-Key: k2' -d '{"text":"Buy milk"}'
curl -b jar $api/notes -H "$json" -H 'Idempotency-Key: k2' -d '{"text":"Buy milk"}'   # again: the same note, not a second one
curl -b jar $api/notes -H "$json" -H 'Idempotency-Key: k3' -d '{"text":""}'
curl $api/notes
curl -b jar $api/notes
curl -b jar $api/audit
```

```json
{"id":"01a2…","owner_id":"01a2…","text":"Buy milk","done":false,"written_at":"2026-12-24T16:24:37.405299Z"}
{"id":"01a2…","owner_id":"01a2…","text":"Buy milk","done":false,"written_at":"2026-12-24T16:24:37.405299Z"}
{"status":422,"code":"input_invalid","faults":[{"field":"text","code":"required"}], …}
{"status":401,"code":"not_signed_in", …}
{"data":[{"text":"Buy milk", …}],"page":1,"page_size":50,"total":1, …}
{"data":[{"action":"notes.post_notes","account":"ann@example.com","op":"insert", …}, …], …}
```

自己写的接口只有三条；`cargo run -- openapi` 会说明这个程序的全部接口，一百多个，`cargo run -- client` 会写出它们的 TypeScript 客户端。有几个要先设好才用得上，例如邮件服务器、直接传到桶用的桶。

接着看：[怎样写一个系统](guide/README.md)（英文），以及两个完整的例子：[一家店](examples/shop)、[地点与传感器](examples/readings)。

## 一个程序，几条命令

| 命令 | 做什么 |
| --- | --- |
| `serve` | 接请求，做定时的事与后台任务 |
| `prepare`、`migrate`、`admin` | 建登录与数据库；改表结构；建第一个管理员 |
| `check` | 部署参数与数据库是不是程序要的样子 |
| `migrate --try`、`fits`、`serve --tried` | 换版本以前：改表会挡住谁；这个程序合不合后来的表（[怎样用](guide/database.md#before-a-version-comes-and-before-one-goes-back)）；新的起不起得来 |
| `machines` | 换掉几个实例以后，会不会没人接请求、没人做到点的事 |
| `files try` | 把放文件的地方或 ClamAV 用到的操作真的走一遍，说哪里要改 |
| `tables` | 印出一种数据的建表草稿 |
| `openapi`、`client`、`proto`、`parts` | 接口说明；TypeScript 客户端；给 gRPC 的 `.proto`；这个系统由什么组成 |
| `seed` | 照你写的种子，把[试用的系统](guide/develop.md)填满 |
| `reset` | 说清空试用的系统会去掉什么；加 `--yes` 就真的清空 |
| `watch` | 系统现在怎样：哪里不对，有没有人收到通知 |
| `audit check`、`audit restored` | [要核对的操作记录](guide/traces.md#whether-it-was-altered)有没有被改过；说明数据库退回到了从前的一天 |
| `rounds`、`tasks` | 到点做的事；等人处理的任务 |
| `env`、`keys rewrap`、`ready` | 全部部署参数与新密钥；换密钥后重新加密；健康检查 |

## 让 AI 来写

AI 写代码难写对，多半是因为写错了没人告诉它。这里会告诉它。让它先读说明书，例如在 `AGENTS.md` 里写：

```md
This system stands on Roka. Before writing, read https://github.com/ZhijieQ/roka/blob/main/guide/README.md and the page it names for the task.
After writing, run `cargo run -- check` and the tests.
```

## 它没有什么

| 没有 | 怎么办 |
| --- | --- |
| 页面、管理后台 | 自己画，要的接口都有 |
| 自己的数据放在别的数据库 | 只有 PostgreSQL：上面很多本事靠它的事务、锁与通知。别人的库可以[接在旁边](guide/sources.md) |
| 组织架构、审批 | 写成你的模块；权限的“处”可以一处套一处，用来表达它们 |
| 备份 | 用 PostgreSQL 的工具，文件另外拷一份；[压起来的旧数据](guide/cold.md#in-a-cheaper-place)要等你的备份说有了，才搬进桶 |
| 多个租户共用一个库 | 一家一套部署 |
| 用 GraphQL 改东西 | HTTP 加 JSON，或 [gRPC](guide/grpc.md)；只看的可以[用 GraphQL 问](guide/graphql.md) |
| 页面之间双向的消息 | 实时更新是单向的；要双向，在模块里挂一段自己的 axum |
| 服务发现、服务网格 | 同一个程序，要几个开几个 |

## 文档

说明书是英文的。

| 看 | 讲什么 |
| --- | --- |
| [总的](guide/README.md) | 怎样写一个系统，什么事看哪一页 |
| [数据](guide/data.md)、[接口](guide/interface.md)、[一次请求](guide/requests.md)、[列表](guide/lists.md)、[实时更新](guide/live.md) | 数据与规则；接口；发了两次的、只是试试的；筛选、排序与搜索；变了就再说一遍的 |
| [传文件](guide/uploads.md)、[文件放哪](guide/files.md)、[病毒](guide/virus.md) | 人传上来的；文件夹或桶；没查过之前不给人的 |
| [删掉的](guide/bin.md)、[旧的](guide/warm.md)、[更旧的](guide/cold.md) | 拿得回来的；挪到旁边、压起来、搬到便宜的地方、再拿回来 |
| [账号](guide/accounts.md)、[权限](guide/rights.md) | 是谁；能做什么、看得到什么 |
| [名单](guide/directory.md)、[替别的系统登录](guide/provider.md)、[别的数据库](guide/sources.md) | 公司有哪些人；别的系统用这里的账号登录；看别人的库、往里写 |
| [任务](guide/tasks.md)、[跟着发生的](guide/follows.md)、[别的系统](guide/outside.md) | 不当场做完的；模块之间；和别的系统来往 |
| [GraphQL](guide/graphql.md)、[gRPC](guide/grpc.md) | 一次问几条接口；给别人的程序用的客户端 |
| [几个实例](guide/instances.md)、[旁边的程序](guide/beside.md)、[数据库](guide/database.md) | 几台机器、一版接一版；一直开在旁边的程序；事务与迁移 |
| [试用的系统](guide/develop.md) | 填上编的数据，坐到每个人的位置上看，随时清空 |
| [痕迹](guide/traces.md)、[通知](guide/notices.md)、[看着自己](guide/watch.md)、[系统设置](guide/settings.md)、[部署](guide/deployment.md) | 操作记录；通知与邮件；出了问题告诉谁；运行中能改的；部署时设什么 |
| [怎样调用](guide/calling.md) | 给写页面、写程序来调接口的人 |

<details>
<summary>有哪些 crate</summary>

系统只依赖 `roka` 一个，编译时用 `roka-build`，写测试再加 `roka-testing`。

| Crate | 是什么 |
| --- | --- |
| `roka` | 把一个系统装起来，它的命令与设置 |
| `roka-core` | 数据、变成 SQL 的规则、权限、事务、操作记录、旧数据 |
| `roka-web`、`roka-schema` | 接口与模块、实时更新、OpenAPI；一个值写成 JSON 是什么样 |
| `roka-accounts`、`roka-oidc`、`roka-permissions` | 账号、第二因素、会话、凭证；到别处登录；角色、授权、分享 |
| `roka-tasks`、`roka-calls`、`roka-streams`、`roka-hooks`、`roka-sources` | 后台任务；调别的系统；Kafka 与 RabbitMQ；Webhook；别的数据库 |
| `roka-directory` | 公司的名单里有哪些人；SCIM 2.0 |
| `roka-mcp`、`roka-oauth` | 给 AI 助手的工具；放助手进来，也让别的系统用这里的账号登录 |
| `roka-graphql`、`roka-grpc` | 一次问几条接口；用 gRPC 调接口 |
| `roka-files`、`roka-cache` | 文件；暂时留着的东西 |
| `roka-mail`、`roka-notices`、`roka-words` | 邮件；收件箱、提醒与往外送的路；多种语言的文字 |
| `roka-database`、`roka-guard`、`roka-values`、`roka-telemetry` | PostgreSQL；密钥与加密；金额、单位与时钟；追踪与指标 |
| `roka-macros`、`roka-build`、`roka-testing` | 派生宏；`build.rs` 里说有哪些文件夹；每个测试一套自己的库 |

</details>

## 改 Roka 自己

`cargo nextest run --workspace`。要有一个 PostgreSQL，地址写在 `APP_TEST_DATABASE_URL`（不写就是 `postgres://postgres:dev@127.0.0.1:54339/postgres`）；测到缓存与桶时，还要 `APP_TEST_CACHE_URL` 处的 Redis 或 Valkey、`APP_TEST_S3_URL` 处的 S3。

## 现在到哪了

Roka 还很新，隔几天就有改动，没有发布过版本：在 `Cargo.toml` 里钉住一个提交（`rev = "…"`），换新的时候准备好跟着改代码。
要改什么、多了什么，写在 [CHANGELOG.md](CHANGELOG.md)（英文）。

上面说的，有些才做好几天。每样都有测试；下面几样，真的试过的只有这些：

| | 试过 | 还没试过 |
| --- | --- | --- |
| gRPC | Rust 写的客户端 | Go、Java、.NET 的客户端；前面有代理 |
| SCIM 2.0 | 测试里的请求 | Entra ID、Okta 这样的真目录 |
| 别的系统用这里的账号登录 | 别家写的一个客户端：Node 的 `openid-client` | OpenID 基金会的官方测试；公司里常用的产品 |
| 别的数据库 | PostgreSQL 18、MySQL 8.4、MariaDB 10.11 | 别的版本 |
| 几台机器、边用边换版本 | 一台机器上的几个实例 | 两台真机器 |

## 许可证

[Apache-2.0](LICENSE)
