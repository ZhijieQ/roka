<p align="center"><img src="guide/figures/hero.zh.svg" alt="Roka：你只写业务，后端其余的已经在那里了。" width="100%"></p>

<div align="center">

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
![Rust 1.100+](https://img.shields.io/badge/Rust-1.100%2B-orange.svg)
![PostgreSQL 16+](https://img.shields.io/badge/PostgreSQL-16%2B-336791.svg)

[English](README.md) | 简体中文

</div>

## Roka 是什么

Roka 是用 Rust 写的后端框架，站在 PostgreSQL 上，什么系统都能用它写。你只要说清：有哪些数据、能对数据做什么、谁能做。登录、权限、操作记录、实时更新、后台任务、Webhook 这些，框架做一次，所有系统都有，而且从第一天起就是配在一起的。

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

改动、操作记录、引出的任务和回答，在同一个事务里提交。 [怎样写](guide/calling.md)

![一个请求怎样走](guide/figures/request.zh.svg)

### 谁看得到什么

在数据那里用 Rust 写一次，怎么读都照它变成 SQL。 [怎样写](guide/data.md#rules)

![谁看得到什么](guide/figures/rule.zh.svg)

### 权限

角色是数据，不是代码：管理员在系统跑着时就能改。 [怎样写](guide/rights.md)

![权限](guide/figures/grants.zh.svg)

### 账号与登录

密码总有，别的设好了才有；短信要自己接一家能发的。登录页面由你自己画。 [怎样写](guide/accounts.md)

![账号与登录](guide/figures/signin.zh.svg)

### 同一个请求发了两次

`POST` 与 `PATCH` 带一个 `Idempotency-Key`。回答和改动存在同一个事务里，留一天。 [怎样写](guide/calling.md)

![同一个请求发了两次](guide/figures/twice.zh.svg)

### 实时更新

页面经 SSE 再拿到一份完整的新回答；不再有权看时就停。 [怎样写](guide/interface.md#live-answers)

![实时更新](guide/figures/live.zh.svg)

### 操作记录

谁、怎样来的、凭哪条授权、每个字段改前改后。标成秘密的只说改过了；加密存的只看得出填上或清空。 [怎样写](guide/traces.md)

![操作记录](guide/figures/history.zh.svg)

### 后台任务

任务、成批的活、到点的事，都和它们的数据一起放在 PostgreSQL 里。 [怎样写](guide/tasks.md)

![后台任务](guide/figures/tasks.zh.svg)

### 调别的系统

登记一个对方，时限与熔断就都有了。每次调用写明能不能重发；不能的，绝不自己再发。 [怎样写](guide/outside.md#other-systems)

![调别的系统](guide/figures/partner.zh.svg)

### 过载

多快、同时几个，部署时能设，每个实例各数各的；某一条贵的接口可以另外定。 [怎样写](guide/deployment.md#of-the-deployment)

![过载](guide/figures/busy.zh.svg)

### Webhook、消息、AI 助手

给助手的工具，就是你标出来的那几条接口。Kafka、RabbitMQ、共用的 Redis 和这些工具都是 Cargo 特性，要用时才编进去。 [怎样写](guide/outside.md#what-other-systems-send)

![Webhook、消息、AI 助手](guide/figures/outside.zh.svg)

### 多开几个实例

大家都要知道的放在库里；各自留在内存里的，一变就作废重读。文件这时要放进桶里。 [怎样写](guide/background.md)

![多开几个实例](guide/figures/instances.zh.svg)

### 写错了

跑一下 `check`：设置、接口、表，哪里对不上，一类一类说全。 [怎样写](guide/README.md#what-says-that-something-is-written-wrongly)

![写错了](guide/figures/early.zh.svg)

## 几分钟跑起来

写一个记事的系统，每人只看得到自己的。要有 Rust 1.100 或更新，数据库用 Docker 起。

**1. 开个头**

```sh
cargo new notes && cd notes && mkdir migrations files
curl -sfO https://raw.githubusercontent.com/ZhijieQ/roka/main/Cargo.lock   # the versions Roka is tested with
docker run -d --name notes-db -e POSTGRES_PASSWORD=dev -p 5432:5432 postgres:18
```

**2. 写三个文件**

`Cargo.toml`

```toml
[package]
name = "notes"
version = "0.1.0"
edition = "2024"

[dependencies]
roka = { git = "https://github.com/ZhijieQ/roka" }
serde = { version = "1", features = ["derive"] }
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
| `check` | 设置与数据库是不是程序要的样子 |
| `files try` | 把放文件的地方（文件夹或桶）用到的操作真的走一遍，说哪里要改 |
| `tables` | 印出一种数据的建表草稿 |
| `openapi`、`client`、`parts` | 接口说明；TypeScript 客户端；这个系统由什么组成 |
| `seed` | 照你写的种子把新库填满给人看，做法和真人做的一样 |
| `rounds`、`tasks` | 到点做的事；等人处理的任务 |
| `env`、`keys rewrap`、`ready` | 全部设置与新密钥；换密钥后重新加密；健康检查 |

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
| 别的数据库 | 只有 PostgreSQL：上面很多本事靠它的事务、锁与通知 |
| 组织架构、审批 | 写成你的模块；权限的“处”可以一处套一处，用来表达它们 |
| 多个租户共用一个库 | 一家一套部署 |
| GraphQL、gRPC | HTTP 加 JSON |
| WebSocket | 实时更新是单向的；要双向，在模块里挂一段自己的 axum |
| 服务发现、服务网格 | 同一个程序，要几个开几个 |

## 文档

说明书是英文的。

| 看 | 讲什么 |
| --- | --- |
| [总的](guide/README.md) | 怎样写一个系统，什么事看哪一页 |
| [数据](guide/data.md)、[文件](guide/files.md)、[接口](guide/interface.md) | 数据与规则；人传上来的；接口、列表、实时更新 |
| [账号](guide/accounts.md)、[权限](guide/rights.md) | 是谁；能做什么、看得到什么 |
| [任务](guide/tasks.md)、[别的系统](guide/outside.md)、[后台](guide/background.md) | 不当场做完的；和别的系统来往；模块之间、实例之间 |
| [痕迹](guide/traces.md)、[设定](guide/settings.md)、[部署](guide/deployment.md) | 操作记录、通知、邮件；运行中能改的；部署时设什么 |
| [怎样调用](guide/calling.md) | 给写页面、写程序来调接口的人 |

## 现在到哪了

Roka 还很新，没有发布过版本：在 `Cargo.toml` 里钉住一个提交（`rev = "…"`），换新的时候准备好跟着改代码。
要改什么、多了什么，写在 [CHANGELOG.md](CHANGELOG.md)（英文）。

## 许可证

[Apache-2.0](LICENSE)
