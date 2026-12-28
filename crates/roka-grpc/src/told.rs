//! What everybody who speaks gRPC expects beside the calls themselves: whether the program is ready (`grpc.health.v1`), and what there
//! is to call, for tools that ask the program itself (`grpc.reflection.v1`, and `v1alpha`, which many still ask by).

use prost::{Message, Oneof};
use prost_types::{
    DescriptorProto, FieldDescriptorProto, FileDescriptorProto, MethodDescriptorProto,
    OneofDescriptorProto, ServiceDescriptorProto,
    descriptor_proto::ReservedRange,
    field_descriptor_proto::{Label, Type},
};

use crate::{
    file::is_optional,
    shape::{Field, Holds, Many, Shape},
};

#[derive(Clone, PartialEq, Message)]
pub(crate) struct HealthAsked {
    #[prost(string, tag = "1")]
    pub service: String,
}
#[derive(Clone, Copy, PartialEq, Message)]
pub(crate) struct Health {
    /// 1: it serves; 2: not now.
    #[prost(int32, tag = "1")]
    pub status: i32,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct Reflected {
    #[prost(string, tag = "1")]
    host: String,
    #[prost(oneof = "Wanted", tags = "3, 4, 5, 6, 7")]
    wanted: Option<Wanted>,
}
#[derive(Clone, PartialEq, Oneof)]
enum Wanted {
    #[prost(string, tag = "3")]
    FileByName(String),
    #[prost(string, tag = "4")]
    FileOf(String),
    #[prost(message, tag = "5")]
    FileOfExtension(Extension),
    #[prost(string, tag = "6")]
    ExtensionsOf(String),
    #[prost(string, tag = "7")]
    Services(String),
}
#[derive(Clone, PartialEq, Message)]
struct Extension {
    #[prost(string, tag = "1")]
    of: String,
    #[prost(int32, tag = "2")]
    number: i32,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct Reflection {
    #[prost(string, tag = "1")]
    valid_host: String,
    #[prost(message, optional, tag = "2")]
    asked: Option<Reflected>,
    #[prost(oneof = "Told", tags = "4, 6, 7")]
    told: Option<Told>,
}
#[derive(Clone, PartialEq, Oneof)]
enum Told {
    #[prost(message, tag = "4")]
    Files(Files),
    #[prost(message, tag = "6")]
    Services(Services),
    #[prost(message, tag = "7")]
    Wrong(Wrong),
}
#[derive(Clone, PartialEq, Message)]
struct Files {
    #[prost(bytes = "bytes", repeated, tag = "1")]
    files: Vec<bytes::Bytes>,
}
#[derive(Clone, PartialEq, Message)]
struct Services {
    #[prost(message, repeated, tag = "1")]
    services: Vec<Named>,
}
#[derive(Clone, PartialEq, Message)]
struct Named {
    #[prost(string, tag = "1")]
    name: String,
}
#[derive(Clone, PartialEq, Message)]
struct Wrong {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    said: String,
}

/// The descriptions a tool may ask for: the system's own file, and the two everybody has.
pub(crate) struct Described {
    /// Each by its name, with all the names it says.
    files: Vec<(String, Vec<String>, bytes::Bytes)>,
    services: Vec<String>,
}

pub(crate) const HEALTH: &str = "grpc.health.v1.Health";
pub(crate) const REFLECTION: [&str; 2] = [
    "grpc.reflection.v1.ServerReflection",
    "grpc.reflection.v1alpha.ServerReflection",
];

impl Described {
    pub(crate) fn of(shape: &Shape) -> Self {
        let all = [described(shape), health()];
        let files = all.into_iter().map(|file| {
            let bytes = file.encode_to_vec().into();
            (file.name().to_owned(), names(&file), bytes)
        });
        let own = shape.services.iter();
        let own = own.map(|one| format!("{}.{}", shape.package, one.name));
        let others = std::iter::once(HEALTH).chain(REFLECTION);
        Self {
            files: files.collect(),
            services: own.chain(others.map(str::to_owned)).collect(),
        }
    }

    /// Whether there is such a service: the program is asked for its health, by its name.
    pub(crate) fn serves(&self, service: &str) -> bool {
        service.is_empty() || self.services.iter().any(|one| one == service)
    }

    pub(crate) fn answer(&self, asked: Reflected) -> Reflection {
        let file = |found: Option<&(String, Vec<String>, bytes::Bytes)>| match found {
            Some((.., bytes)) => Told::Files(Files {
                files: vec![bytes.clone()],
            }),
            None => wrong(5, "there is none of that name"),
        };
        let told = match &asked.wanted {
            Some(Wanted::FileByName(name)) => file(self.files.iter().find(|one| one.0 == *name)),
            Some(Wanted::FileOf(name)) => file(self.files.iter().find(|one| one.1.contains(name))),
            Some(Wanted::Services(_)) => {
                let services = self
                    .services
                    .iter()
                    .map(|name| Named { name: name.clone() });
                Told::Services(Services {
                    services: services.collect(),
                })
            }
            Some(Wanted::FileOfExtension(_) | Wanted::ExtensionsOf(_)) => {
                wrong(5, "there are no extensions")
            }
            None => wrong(3, "nothing is asked"),
        };
        Reflection {
            valid_host: asked.host.clone(),
            asked: Some(asked),
            told: Some(told),
        }
    }
}

fn wrong(code: i32, said: &str) -> Told {
    Told::Wrong(Wrong {
        code,
        said: said.to_owned(),
    })
}

/// All that a file says, by the whole name.
fn names(file: &FileDescriptorProto) -> Vec<String> {
    let package = file.package();
    let mut all = Vec::new();
    for service in &file.service {
        let name = format!("{package}.{}", service.name());
        all.extend(
            service
                .method
                .iter()
                .map(|one| format!("{name}.{}", one.name())),
        );
        all.push(name);
    }
    let mut next: Vec<_> = file
        .message_type
        .iter()
        .map(|one| (package.to_owned(), one))
        .collect();
    while let Some((within, message)) = next.pop() {
        let name = format!("{within}.{}", message.name());
        next.extend(message.nested_type.iter().map(|one| (name.clone(), one)));
        all.push(name);
    }
    all
}

fn described(shape: &Shape) -> FileDescriptorProto {
    let whole = |it: usize| {
        let name = shape.messages.get(it).map_or("", |one| one.name.as_str());
        format!(".{}.{name}", shape.package)
    };
    let services = shape.services.iter().map(|service| ServiceDescriptorProto {
        name: Some(service.name.clone()),
        method: service
            .methods
            .iter()
            .map(|method| MethodDescriptorProto {
                name: Some(method.name.clone()),
                input_type: Some(whole(method.asks)),
                output_type: Some(whole(method.gives)),
                server_streaming: method.live.then_some(true),
                ..MethodDescriptorProto::default()
            })
            .collect(),
        ..ServiceDescriptorProto::default()
    });
    let services = services.collect();
    let mut messages: Vec<DescriptorProto> = Vec::new();
    for message in &shape.messages {
        let whole_name = format!(".{}.{}", shape.package, message.name);
        let mut told = DescriptorProto {
            name: message.name.rsplit('.').next().map(str::to_owned),
            ..DescriptorProto::default()
        };
        for field in &message.fields {
            fields(&mut told, field, &whole_name, &whole);
        }
        told.reserved_range = message
            .reserved
            .iter()
            .filter_map(|one| {
                let start = i32::try_from(*one).ok()?;
                Some(ReservedRange {
                    start: Some(start),
                    end: Some(start + 1),
                })
            })
            .collect();
        let Some((within, _)) = message.name.rsplit_once('.') else {
            messages.push(told);
            continue;
        };
        match messages.iter_mut().find(|one| one.name() == within) {
            Some(within) => within.nested_type.push(told),
            None => messages.push(DescriptorProto {
                name: Some(within.to_owned()),
                nested_type: vec![told],
                ..DescriptorProto::default()
            }),
        }
    }
    FileDescriptorProto {
        name: Some(format!("{}.proto", shape.package)),
        package: Some(shape.package.clone()),
        message_type: messages,
        service: services,
        syntax: Some("proto3".to_owned()),
        ..FileDescriptorProto::default()
    }
}

fn fields(
    into: &mut DescriptorProto,
    field: &Field,
    within: &str,
    whole: &impl Fn(usize) -> String,
) {
    let (kind, of) = match field.holds {
        Holds::Text | Holds::Json => (Type::String, None),
        Holds::Bool => (Type::Bool, None),
        Holds::Int32 => (Type::Int32, None),
        Holds::Int64 => (Type::Int64, None),
        Holds::Double => (Type::Double, None),
        Holds::Message(it) => (Type::Message, Some(whole(it))),
    };
    let one = |name: &str, number: u32, kind: Type, of: Option<String>, label: Label| {
        let mut one = FieldDescriptorProto {
            name: Some(name.to_owned()),
            number: i32::try_from(number).ok(),
            type_name: of,
            ..FieldDescriptorProto::default()
        };
        one.set_type(kind);
        one.set_label(label);
        one
    };
    let named = match field.many {
        Many::One => {
            let mut told = one(&field.name, field.number, kind, of, Label::Optional);
            if is_optional(field) {
                told.proto3_optional = Some(true);
                told.oneof_index = i32::try_from(into.oneof_decl.len()).ok();
                into.oneof_decl.push(OneofDescriptorProto {
                    name: Some(format!("_{}", field.name)),
                    ..OneofDescriptorProto::default()
                });
            }
            told
        }
        Many::List => one(&field.name, field.number, kind, of, Label::Repeated),
        Many::Named => {
            let entry = format!("{}Entry", crate::shape::pascal(&field.name));
            into.nested_type.push(DescriptorProto {
                name: Some(entry.clone()),
                field: vec![
                    one("key", 1, Type::String, None, Label::Optional),
                    one("value", 2, kind, of, Label::Optional),
                ],
                options: Some(prost_types::MessageOptions {
                    map_entry: Some(true),
                    ..prost_types::MessageOptions::default()
                }),
                ..DescriptorProto::default()
            });
            let of = Some(format!("{within}.{entry}"));
            one(
                &field.name,
                field.number,
                Type::Message,
                of,
                Label::Repeated,
            )
        }
    };
    into.field.push(named);
}

/// `grpc/health/v1/health.proto`, as far as it is answered here.
fn health() -> FileDescriptorProto {
    let field = |name: &str, kind: Type, of: Option<&str>| {
        let mut one = FieldDescriptorProto {
            name: Some(name.to_owned()),
            number: Some(1),
            type_name: of.map(str::to_owned),
            ..FieldDescriptorProto::default()
        };
        one.set_type(kind);
        one.set_label(Label::Optional);
        one
    };
    let method = |name: &str, live: bool| MethodDescriptorProto {
        name: Some(name.to_owned()),
        input_type: Some(".grpc.health.v1.HealthCheckRequest".to_owned()),
        output_type: Some(".grpc.health.v1.HealthCheckResponse".to_owned()),
        server_streaming: live.then_some(true),
        ..MethodDescriptorProto::default()
    };
    let status = ["UNKNOWN", "SERVING", "NOT_SERVING", "SERVICE_UNKNOWN"];
    let status = (0..).zip(status);
    let status = status.map(|(number, name)| prost_types::EnumValueDescriptorProto {
        name: Some(name.to_owned()),
        number: Some(number),
        options: None,
    });
    let message = |name: &str, field: FieldDescriptorProto| DescriptorProto {
        name: Some(name.to_owned()),
        field: vec![field],
        ..DescriptorProto::default()
    };
    let of = ".grpc.health.v1.HealthCheckResponse.ServingStatus";
    FileDescriptorProto {
        name: Some("grpc/health/v1/health.proto".to_owned()),
        package: Some("grpc.health.v1".to_owned()),
        message_type: vec![
            message("HealthCheckRequest", field("service", Type::String, None)),
            DescriptorProto {
                enum_type: vec![prost_types::EnumDescriptorProto {
                    name: Some("ServingStatus".to_owned()),
                    value: status.collect(),
                    ..prost_types::EnumDescriptorProto::default()
                }],
                ..message("HealthCheckResponse", field("status", Type::Enum, Some(of)))
            },
        ],
        service: vec![ServiceDescriptorProto {
            name: Some("Health".to_owned()),
            method: vec![method("Check", false), method("Watch", true)],
            ..ServiceDescriptorProto::default()
        }],
        syntax: Some("proto3".to_owned()),
        ..FileDescriptorProto::default()
    }
}
