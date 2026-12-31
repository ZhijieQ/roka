<p align="center"><img src="guide/figures/hero.zh.svg" alt="Roka：你只写业务，后端其余的已经在那里了。" width="100%"></p>

<div align="center">

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
![Rust 1.100+](https://img.shields.io/badge/Rust-1.100%2B-orange.svg)
![PostgreSQL 16+](https://img.shields.io/badge/PostgreSQL-16%2B-336791.svg)

[English](README.md) | 简体中文

</div>

## Roka 是什么

Roka 是用 Rust 写的后端框架，站在 PostgreSQL 上。你只要说清：有哪些数据、能对数据做什么、谁能做。登录、权限、操作记录、文件、实时更新、后台任务这些，框架做一次，所有系统都有，而且从第一天起就是配在一起的。

**适合**：很多人权限各不相同、在同一批数据上做事的系统，例如网店、预订、后台管理、公司内部的系统。**不适合**：主库不想用 PostgreSQL；多个租户共用一个库；要一个不再大改的框架：Roka 还很新，[还没有发布过版本](#现在到哪了)。

比一般的 Web 框架多出来的：

- **默认就安全**：接口没写谁能用，编译不过；一条数据谁看得到，不管从哪里读都由同一条规则决定。
- **没有做一半的事**：改动、操作记录、任务、回答是一个事务。同一个请求带同一个键发两次，只做一次。
- **开始只要跑一个服务**：PostgreSQL，16 或更新。队列、缓存、身份服务，想要时才加。
- **一件事一种写法**：要选的少，要学的少，到处的代码都一个样子。
- **写错了早知道**：编译时、启动时或测试时就说，说清在哪、缺什么。

![一个程序，一个数据库](guide/figures/overview.zh.svg)

## 一眼看全

标了 ◦ 的是 Cargo 特性，要用时才编进去。

| 想找 | 在这里 |
| --- | --- |
| **接口与请求** | |
| REST、JSON、OpenAPI、TypeScript 客户端 | [接口](#接口rest-与-openapi) |
| 事务、查输入、错误代号 | [一个请求怎样走](#一个请求怎样走) |
| 幂等键、放心重试 | [同一个请求发了两次](#同一个请求发了两次) |
| 筛选、排序、分页、搜索、报表、导出 CSV | [列表、搜索与导出](#列表搜索与导出) |
| 表单、试跑、乐观锁 | [表单](#表单试一试别人先改过了) |
| GraphQL ◦、gRPC ◦ | [GraphQL 与 gRPC](#graphql-与-grpc) |
| **人与权限** | |
| 密码、通行密钥、两步验证、登录会话、API 密钥、访客 | [账号与登录](#账号与登录) |
| 单点登录 SSO、OpenID Connect、SCIM ◦、给别的系统当登录的一方 ◦ | [SSO 与 SCIM](#sso-单点登录scim-与公司别的系统) |
| RBAC、角色、管哪里、分享、两步不许同一个人做 | [权限与角色](#权限与角色) |
| 行级数据权限 | [谁看得到什么](#谁看得到什么) |
| 藏起与加密的字段、导出与清掉个人信息、GDPR | [个人信息](#个人信息与敏感字段) |
| **数据与文件** | |
| 多数据源：另一个 PostgreSQL ◦、MySQL ◦、MariaDB ◦ | [几个数据库](#几个数据库多数据源) |
| 审计日志、被人改过查得出来 | [操作记录](#操作记录审计日志) |
| 撤销删除、回收站 | [回收站](#回收站) |
| 上传文件、S3、缩略图、查病毒 | [文件与上传](#文件与上传) |
| 旧数据归档 | [旧数据](#旧数据) |
| 金额、单位、不跳号的单号、工作日 | [字段](guide/values.md)、[工作日历](guide/settings.md#by-the-calendar-of-who-works) |
| **后台与实时** | |
| 任务队列、重试、定时任务、时限 | [任务与定时](#任务与定时) |
| 实时推送、WebSocket、SSE、谁也在看 | [实时更新](#实时更新) |
| 邮件、通知、提醒、多种语言 | [通知](#通知邮件与多种语言) |
| **对接** | |
| 收发 Webhook、调别家的接口、Kafka ◦、RabbitMQ ◦ | [Webhook 与消息](#webhook对接kafka-与-rabbitmq) |
| 给 AI 助手的工具、MCP ◦ | [AI 助手](#给-ai-助手的工具mcp) |
| **跑起来以后** | |
| 扩容、放在 Redis 里共用的缓存 ◦、开在旁边的程序 ◦ | [多开几个实例](#多开几个实例) |
| 不停机更新、数据库迁移 | [换一个新版本](#换一个新版本不停机) |
| 监控、告警、日志、OpenTelemetry、性能分析 ◦ | [监控](#监控日志与指标) |
| 限流、CSRF、SSRF、熔断 | [攻击与过载](#攻击与过载) |
| 拿来演示、教人、测试的沙箱 | [试用的系统](#试用的系统沙箱) |
| **写代码的时候** | |
| 检查、测试、让 AI 写 | [写错了](#写错了早知道)、[测试](#测试)、[AI](#让-ai-来写) |

不在里面的：[它没有什么](#它没有什么)。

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

往下写以前：`.env` 里有密钥，不要放进 git；`files` 是放上传文件的文件夹；你的 `Cargo.lock` 记着用的是 Roka 的哪个提交，自己更新它以前不会变。

接着看：[怎样写一个系统](guide/README.md)（英文），以及两个完整的例子：[一家店](examples/shop)、[地点与传感器](examples/readings)。

## 接口与请求

### 接口、REST 与 OpenAPI

地址、给谁用、谁来做，写这三样，检查、OpenAPI 3.1 说明、TypeScript 客户端都跟着有。`openapi --since` 会拦下改坏了调用方的改动。 [怎样写](guide/interface.md#a-route)

![接口](guide/figures/route.zh.svg)

### 一个请求怎样走

改动、操作记录、引出的任务和回答，在同一个事务里提交。填的内容先查过；做不了的，回一个程序认得的代号。多快、同时几个，一开始就有限制。 [调用方会遇到什么](guide/calling.md)

![一个请求怎样走](guide/figures/request.zh.svg)

### 同一个请求发了两次

`POST` 与 `PATCH` 是幂等的：要带一个 `Idempotency-Key`（不带回 400），同一个键一天之内得到同一个回答，它和改动存在同一个事务里。多做一次也没关系的那几条，不用带。 [怎样写](guide/requests.md)

![同一个请求发了两次](guide/figures/twice.zh.svg)

### 列表、搜索与导出

筛选、排序、分页、搜索、导出 CSV，在一张列表上说一次就有，不用写 SQL；报表与导出，设了只读副本就从副本读。 [怎样写](guide/lists.md)

![列表、搜索与导出](guide/figures/lists.zh.svg)

### 表单、试一试、别人先改过了

页面可以先问要填什么，可以试一遍而什么也不留下；别人先改过了，绝不会盖掉他的（乐观锁）。 [怎样写](guide/requests.md#what-has-to-be-filled-in)

![表单、试一试、别人先改过了](guide/figures/forms.zh.svg)

### GraphQL 与 gRPC

用 [GraphQL](guide/graphql.md)，一次问好几条接口，每条只要要的几栏；只能问，不能改，问得太多的不碰数据库就拒绝。用 [gRPC](guide/grpc.md)，别的程序拿一份 `.proto` 生成客户端，用标准的 protobuf 调同一批接口，这一份由命令 `proto` 从你的接口写出来；只有传文件不走它。Cargo 特性 `graphql`、`grpc`；gRPC [只用 Rust 的客户端试过](#现在到哪了)。

![GraphQL 与 gRPC](guide/figures/ways.zh.svg)

## 人与权限

### 账号与登录

密码、通行密钥、两步验证一开始就有；邮件链接、短信验证码、别家登录，设好了才有。自己看得到、结束得了的每一处登录，给程序的凭证，只进得了几条接口的访客，以别人的身份看系统，也都有。登录页面由你自己画。 [怎样设](guide/login.md)

![账号与登录](guide/figures/signin.zh.svg)

### SSO 单点登录、SCIM 与公司别的系统

单点登录两个方向都行：员工用[公司的统一登录](guide/login.md#what-is-there-by-itself)进来；公司别的系统[用这里的账号登录](guide/provider.md)。都走 OpenID Connect；公司只有 SAML 或 LDAP 的，中间放一个代理，例如 Keycloak。公司的[名单](guide/directory.md)用 SCIM 2.0 送来现在有哪些人；来了的人建账号、走了的人停账号，这一段由你写。Cargo 特性 `oidc`（平常就带）、`provider`、`directory`；[各用什么试过](#现在到哪了)。

![SSO 单点登录、SCIM 与公司别的系统](guide/figures/firm.zh.svg)

### 权限与角色

基于角色的权限（RBAC），还说得出管哪里、从哪天到哪天，能单独分享、能代班，也能定下哪两步不许同一个人做。角色是数据，不是代码：管理员在系统跑着时就能改，下一个请求就算数。 [怎样写](guide/rights.md)

![权限](guide/figures/grants.zh.svg)

### 谁看得到什么

行级的数据权限，在数据那里用 Rust 写一次，看一条、列表、个数、导出都照它变成 SQL（不是 PostgreSQL 自带的行级安全）。你自己写的 SQL 碰到这些表，不照这条规则、又没写明为什么，就报错。 [怎样写](guide/data.md#rules)

![谁看得到什么](guide/figures/rule.zh.svg)

### 个人信息与敏感字段

一个字段可以藏起、盖住或加密；一个人可以拿到系统记着的关于他的一切，也可以要求忘掉他，GDPR 这类法律给了人这两样权利。 [字段](guide/rights.md#fields-only-some-see)、[忘掉一个人](guide/accounts.md#what-is-known-of-him-and-forgetting-him)

![个人信息与敏感字段](guide/figures/personal.zh.svg)

## 几个数据库（多数据源）

一个系统接多个数据源：自己的数据在自己的 PostgreSQL 里，旁边再接几个别的库，登记几个就有几个，可以是另一个 PostgreSQL、MySQL 或 MariaDB，是你的还是别人的都行。Cargo 特性：只接 PostgreSQL 用 `sources`，三种都要用 `mysql`。 [怎样写](guide/sources.md)

![几个数据库](guide/figures/sources.zh.svg)

```rust
use roka::prelude::*;
use roka::sources::{MayWrite, Source};

const STOCK: Source<MayWrite> =
    Source::postgres("stock", "STOCK_URL", "The database of the warehouse").may_write();
const BOOKS: Source = Source::mysql(
    "books",
    "BOOKS_URL",
    "The books of the firm, only looked at",
);

pub fn app() -> App {
    App::new("shop", "1.0.0").source(STOCK).source(BOOKS)
}
```

`STOCK_URL` 和别的部署参数一样，写在环境变量或 `.env` 里。MariaDB 也用 `Source::mysql`。列出那边的哪几张表、谁看得到哪几条，[一种数据一种数据地写](guide/sources.md#records)。

- **照这里给的权限**：谁看得到那边的哪几条，直接写进发过去的那句 SQL。
- **没写 `.may_write()` 就只能看**：改它的代码编译不过，连过去的连接本身也只能读。
- **和自己的表一样问**：分页、筛选、排序、搜索。那边的数据没有的：分组、导出、实时更新、回收站。
- **在[试用的系统](#试用的系统沙箱)里平常走模拟**，有人改成真的才去连。
- **没有**：跨两个库的事务；自动同步。往那边写，操作记录里前后各有一行，但不在自己那次改动的事务里：要跟着变的，用任务去写。

## 数据与文件

### 操作记录（审计日志）

每次改动都记：谁、怎样来的、凭哪条授权、每个字段改前改后；被拒绝的也记。直接拿到数据库的人改得了这份记录本身；管理员选了要核对的那几种数据（一开始一种也没选），它们的记录就带签名，被改、被删、被加了哪一行查得出来，并告诉管系统的人。 [防不住什么](guide/traces.md#whether-it-was-altered)。 [怎样写](guide/traces.md)

![操作记录](guide/figures/history.zh.svg)

### 回收站

删掉的整份放在这里，拿回来时明细、附件、分享都在。原来的表里没有它了，所以列表和报表不用另外排除。 [怎样写](guide/bin.md)

![回收站](guide/figures/bin.zh.svg)

### 文件与上传

上传的文件放在文件夹或 S3 桶里（[用什么试过](#现在到哪了)），大的分片传，断了接着传，也能由浏览器直接传进桶；看得到那条数据的人才看得到它的文件。照片会摆正、去掉拍摄地点、另存一张小图。装了 ClamAV，没查过的文件谁也拿不到；没装就不查。 [上传](guide/uploads.md)、[文件放哪](guide/files.md)

![文件](guide/figures/files.zh.svg)

### 旧数据

归档：一种数据怎样算办完了、过多少天搬到旁边的表、再过多久压缩成块，由你说。天天用的表一直不大，系统自己什么也不删。旧的，列表和 `find` 照样查得到；压缩了的那些，你自己写的 SQL 看不到。 [怎样写](guide/warm.md)

![旧数据](guide/figures/old.zh.svg)

## 后台与实时

### 任务与定时

后台任务、成批的活、一条数据的时限、定时任务（cron 做的那些），都和它们的数据一起放在 PostgreSQL 里，不用另跑一个队列。没做成的会再试，试完了还不行就等人处理。`serve` 就会做它们，定时的开几个实例也只做一次；时间写成每隔多久、每天、每个工作日、每周、每月，不用 cron 的写法。 [怎样写](guide/tasks.md)

![任务与定时](guide/figures/tasks.zh.svg)

### 实时更新

实时推送：东西一变，页面再拿到一份完整的新回答；不再有权看时就停。一页上的内容合用一条 WebSocket；程序只跟一样东西的，用 SSE。还有谁开着同一条数据，也看得到。 [怎样写](guide/live.md)

![实时更新](guide/figures/live.zh.svg)

### 通知、邮件与多种语言

通知进站内的箱子，也可以寄邮件，或走你自己接上的渠道，例如短信；用收的人的语言说。提醒会一直在，直到那件事办完。 [怎样写](guide/notices.md)

![通知、邮件与多种语言](guide/figures/notices.zh.svg)

## 对接

### Webhook、对接、Kafka 与 RabbitMQ

发出去的 Webhook 带签名，收进来的每条只做一次。Kafka 与 RabbitMQ，和改动一起说出去，也听得进来。每次调别的系统，都写明能不能重发；不能的，绝不自己再发。Cargo 特性 `kafka`、`rabbitmq`。 [调用与消息](guide/outside.md)、[收 Webhook](guide/hooks.md)

![Webhook、对接、Kafka 与 RabbitMQ](guide/figures/outside.zh.svg)

### 给 AI 助手的工具（MCP）

工具就是你标出来给助手用的接口。谁的助手由谁自己放进来，走 MCP；要改东西的，等他点了头才做。Cargo 特性 `assistants`。 [怎样写](guide/interface.md#a-route)

![给 AI 助手的工具](guide/figures/assistants.zh.svg)

## 跑起来以后

全在一个程序里：`serve` 跑起来，`env` 写出每一项部署参数和它是什么，`migrate` 把表改到最新，`check` 说哪里对不上。 [全部命令](guide/commands.md)、[部署时设什么](guide/deployment.md)、[管理员运行中能改什么](guide/settings.md)

### 多开几个实例

扩容：同一个程序再开一个。大家都要知道的放在库里；系统设置、角色一改，每个实例的下一个请求就照新的算。缓存可以放在 Redis 里共用（Cargo 特性 `redis`）；起来很慢的程序，例如一个模型、一个转换程序，可以[一直开在旁边](guide/beside.md)（`programs`）。 [怎样做](guide/instances.md)

![多开几个实例](guide/figures/instances.zh.svg)

### 换一个新版本，不停机

滚动更新，前面要有代理：先用 `migrate --try` 与 `fits` 问清新旧两版能不能同时跑；再 `migrate`，起新的，等它好了，让代理把请求转给它，最后叫旧的交班（`SIGUSR1`）。[到现在只在一台机器上试过](#现在到哪了)。 [怎样做](guide/instances.md#one-after-another)

![换一个新版本](guide/figures/handover.zh.svg)

### 监控、日志与指标

系统自己看着自己：管它的人会收到哪里不对、有什么影响、先做什么。日志是 JSON；追踪与指标送到 OpenTelemetry（走 HTTP 的 OTLP）：一个请求、它的 SQL、它派的任务是同一条追踪；编进特性 `profiling`，还能拿 pprof 的文件。 [看着自己](guide/watch.md)、[日志、追踪、指标](guide/traces.md#logs-traces-and-metrics)

![监控](guide/figures/watch.zh.svg)

### 攻击与过载

每条接口从一开始就有限流、防 CSRF 和安全头；往外调的，有熔断，也挡住用填的地址够到内网（SSRF）。大流量的攻击要由前面的代理挡。 [有哪些](guide/deployment.md#what-is-held-off-by-itself)

![攻击与过载](guide/figures/guarded.zh.svg)

### 试用的系统（沙箱）

你的系统另起一套，拿来演示、教人、测试，填上编好的数据，随时清空。邮件、Webhook、消息、别的数据库、对接的每一家，各自选模拟还是真的；对方会怎么答，由你写。 [怎样写](guide/develop.md)

![试用的系统](guide/figures/trying.zh.svg)

## 写代码的时候

### 写错了，早知道

跑一下 `check`：部署参数、接口、表，哪里对不上，一类一类说全。 [什么在哪里说](guide/README.md#what-says-that-something-is-written-wrongly)

![写错了](guide/figures/early.zh.svg)

### 测试

`roka-testing` 给每个测试起一整套系统，用自己的一个库，像页面那样去问它。 [怎样写](guide/README.md#tests)

![测试](guide/figures/tests.zh.svg)

### 让 AI 来写

AI 写代码难写对，多半是因为写错了没人告诉它。这里会告诉它。让它先读说明书，例如在 `AGENTS.md` 里写：

```md
This system stands on Roka. Before writing, read https://github.com/ZhijieQ/roka/blob/main/guide/README.md and the page it names for the task.
After writing, run `cargo run -- check` and the tests.
```

## 它没有什么

| 没有 | 怎么办 |
| --- | --- |
| 页面、管理后台 | 自己画，要的接口都有 |
| 自己的数据放在别的数据库 | 只有 PostgreSQL：上面很多本事靠它的事务、锁与通知。别的库可以[接在旁边](#几个数据库多数据源) |
| 跨两个库的事务、自动同步两个库 | 用任务写到那一边，没成会再来 |
| 组织架构、审批 | 写成你的模块；权限能按地点给，地点可以一层套一层，用来表达它们 |
| 备份 | 用 PostgreSQL 的工具，文件另外拷一份；[压缩了的旧数据](guide/cold.md#in-a-cheaper-place)要等你的备份说有了，才搬进桶 |
| 多个租户共用一个库 | 一家一套部署 |
| 用 GraphQL 改东西 | HTTP 加 JSON，或 [gRPC](guide/grpc.md) |
| 页面之间双向的消息 | 实时更新是单向的；要双向，在模块里挂一段自己的 axum |
| SAML、LDAP | 中间放一个会讲 OpenID Connect 的代理，例如 Keycloak |
| 按相关度排的搜索、同义词 | 旁边另接一个搜索引擎；列表的搜索找含有这几个词的 |
| 服务发现、服务网格 | 同一个程序，要几个开几个 |
| 功能开关 | 管理员改得了的[系统设置](guide/settings.md) |

## 现在到哪了

Roka 还很新，隔几天就有改动，没有发布过版本：你的 `Cargo.lock` 记着用的是哪个提交，想写明就在 `Cargo.toml` 里加 `rev = "…"`；换新的时候准备好跟着改代码。
要改什么、多了什么，写在 [CHANGELOG.md](CHANGELOG.md)（英文）。

上面说的，有些才做好几天。差不多每样都有测试；下面写明测试时对面是什么，还有什么没碰过：

| | 试过 | 还没试过 |
| --- | --- | --- |
| gRPC | Rust 写的客户端 | Go、Java、.NET 的客户端；前面有代理 |
| SCIM 2.0 | 测试里的请求 | Entra ID、Okta 这样的真目录 |
| 用公司的统一登录进来（OIDC） | 测试里的替身 | Google、Entra ID、Keycloak |
| 别的系统用这里的账号登录 | 别家写的一个客户端：Node 的 `openid-client` | OpenID 基金会的官方测试；公司里常用的产品 |
| 自己的数据库 | 每次都用 PostgreSQL 18，隔一阵用 16 | |
| 旁边别的数据库 | PostgreSQL 18、MySQL 8.4、MariaDB 10.11 | 别的版本 |
| 文件放在桶里 | 会讲 S3 的 `versitygw` | 公有云的桶 |
| Kafka、RabbitMQ、共用的缓存、ClamAV | 容器里的真程序（缓存用的是 Valkey） | 长时间、大流量地跑 |
| 通行密钥 | 测试里编的设备 | 真的手机、指纹器、安全钥匙 |
| 给助手的工具（MCP） | 测试里的请求 | 大家在用的那些助手 |
| 送出去的追踪与指标（OTLP） | 真的 OpenTelemetry Collector，以及后面接着 Tempo、Prometheus 的 Grafana；不在、很慢、说太忙：假的一端 | 自己签的证书的 https |
| 几台机器、边用边换版本 | 一台机器上的几个实例 | 两台真机器 |

## 文档

说明书是英文的。

- [说明书](guide/README.md)：怎样写一个系统，什么事看哪一页。
- [怎样调用](guide/calling.md)：给写页面、写程序来调接口的人。
- [命令](guide/commands.md)与[部署](guide/deployment.md)：给管着它跑的人。
- 两个完整的系统：[一家店](examples/shop)、[地点与传感器](examples/readings)。
- [有哪些 crate](guide/README.md#the-crates)：每个是什么；每个调用答应什么，看 `cargo doc`。

## 改 Roka 自己

`cargo nextest run --workspace`。要有一个 PostgreSQL，地址写在 `APP_TEST_DATABASE_URL`（不写就是 `postgres://postgres:dev@127.0.0.1:54339/postgres`）；测到缓存与桶时，还要 `APP_TEST_CACHE_URL` 处的 Redis 或 Valkey、`APP_TEST_S3_URL` 处的 S3。

要另一个程序才跑得了的、只为量快慢的，平常跳过，点名才跑，机器上不要同时跑别的：`cargo nextest run -p roka-tests --run-ignored only --no-capture -E 'test(brokers::)'`。

| 哪一组 | 要什么 |
| --- | --- |
| `brokers::` | `APP_TEST_KAFKA_URL` 处的 Kafka，`APP_TEST_AMQP_URL` 处的 RabbitMQ |
| `sources::` | `APP_TEST_MYSQL_URL` 处的 MySQL，`APP_TEST_MARIADB_URL` 处的 MariaDB |
| `viruses::` | `APP_TEST_CLAMAV` 处的 ClamAV |
| `load::`、`swift::` | 不要别的，加上 `--release`：HTTP 每秒几个请求；同样的事 HTTP 与 gRPC 各多快 |

## 许可证

[Apache-2.0](LICENSE)
