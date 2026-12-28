use serde_json::{Map, Value, json};

pub(crate) const USER: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
pub(crate) const GROUP: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
pub(crate) const ENTERPRISE: &str = "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum As {
    Text,
    Flag,
    Bytes,
    Link,
    Parts(&'static [Field]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Field {
    pub name: &'static str,
    pub says: &'static str,
    pub is: As,
    pub many: bool,
    pub needed: bool,
    pub ours: bool,
}

const fn text(name: &'static str, says: &'static str) -> Field {
    Field {
        name,
        says,
        is: As::Text,
        many: false,
        needed: false,
        ours: false,
    }
}
impl Field {
    const fn needed(self) -> Self {
        Self {
            needed: true,
            ..self
        }
    }
    const fn ours(self) -> Self {
        Self { ours: true, ..self }
    }
    const fn is(self, is: As) -> Self {
        Self { is, ..self }
    }
}
const fn many(name: &'static str, says: &'static str, parts: &'static [Field]) -> Field {
    Field {
        many: true,
        ..text(name, says).is(As::Parts(parts))
    }
}

const TYPE: Field = text("type", "What kind it is: work, home, mobile");
const SHOWN: Field = text("display", "A name for people to read");
const PRIMARY: Field = text("primary", "The one that is used first").is(As::Flag);
const VALUES: &[Field] = &[text("value", "The value"), SHOWN, TYPE, PRIMARY];

const PERSON: &[Field] = &[
    text("userName", "What he is known by there; nobody else has it").needed(),
    text("name", "The parts of his name").is(As::Parts(&[
        text("formatted", "The full name, as it is written"),
        text("familyName", "The family name"),
        text("givenName", "The given name"),
        text("middleName", "The middle name"),
        text("honorificPrefix", "What stands before it"),
        text("honorificSuffix", "What stands after it"),
    ])),
    text("displayName", "The name shown to people"),
    text("nickName", "What he is called casually"),
    text("profileUrl", "A page about him").is(As::Link),
    text("title", "His title"),
    text("userType", "How he belongs to the firm"),
    text("preferredLanguage", "The language he reads"),
    text("locale", "How dates and numbers are written for him"),
    text("timezone", "His time zone"),
    text("active", "Whether he is there").is(As::Flag),
    many("emails", "His addresses for mail", VALUES),
    many("phoneNumbers", "His telephone numbers", VALUES),
    many("ims", "His addresses for messages", VALUES),
    many(
        "photos",
        "Pictures of him",
        &[
            text("value", "Where it is").is(As::Link),
            SHOWN,
            TYPE,
            PRIMARY,
        ],
    ),
    many(
        "addresses",
        "Where he lives or works",
        &[
            text("formatted", "The whole address, as it is written"),
            text("streetAddress", "The street and the number"),
            text("locality", "The town"),
            text("region", "The region"),
            text("postalCode", "The postal code"),
            text("country", "The country"),
            TYPE,
            PRIMARY,
        ],
    ),
    many(
        "groups",
        "The groups he is in; altered at the group",
        &[
            text("value", "The id of the group").ours(),
            text("$ref", "Where the group is").is(As::Link).ours(),
            text("display", "The name of the group").ours(),
        ],
    )
    .ours(),
    many("entitlements", "What he is entitled to there", VALUES),
    many("roles", "His roles there", VALUES),
    many(
        "x509Certificates",
        "His certificates",
        &[
            text("value", "The certificate").is(As::Bytes),
            SHOWN,
            TYPE,
            PRIMARY,
        ],
    ),
];
const AT_THE_FIRM: &[Field] = &[
    text("employeeNumber", "His number as an employee"),
    text("costCenter", "His cost centre"),
    text("organization", "The organisation he is in"),
    text("division", "The division he is in"),
    text("department", "The place of work he is in"),
    text("manager", "Who is above him").is(As::Parts(&[
        text("value", "The id of who is above him"),
        text("$ref", "Where that one is").is(As::Link),
        text("displayName", "The name of that one"),
    ])),
];
const TEAM: &[Field] = &[
    text("displayName", "The name of the group; no other has it").needed(),
    many(
        "members",
        "Who is in it",
        &[
            text("value", "The id of the member"),
            text("$ref", "Where the member is").is(As::Link),
            text("type", "User or Group"),
            SHOWN,
        ],
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Of {
    Person,
    Team,
}

impl Of {
    pub fn core(self) -> &'static str {
        match self {
            Self::Person => USER,
            Self::Team => GROUP,
        }
    }
    pub fn fields(self) -> &'static [Field] {
        match self {
            Self::Person => PERSON,
            Self::Team => TEAM,
        }
    }
    pub fn type_name(self) -> &'static str {
        match self {
            Self::Person => "User",
            Self::Team => "Group",
        }
    }
    pub fn place(self) -> &'static str {
        match self {
            Self::Person => "Users",
            Self::Team => "Groups",
        }
    }
}

pub(crate) fn same(one: &str, other: &str) -> bool {
    one.eq_ignore_ascii_case(other)
}

pub(crate) fn is_core(schema: &str) -> bool {
    same(schema, USER) || same(schema, GROUP)
}

pub(crate) fn fields_of(of: Of, schema: Option<&str>) -> &'static [Field] {
    match schema {
        Some(schema) if same(schema, ENTERPRISE) => AT_THE_FIRM,
        Some(schema) if !is_core(schema) => &[],
        _ => of.fields(),
    }
}

pub(crate) fn field(fields: &'static [Field], name: &str) -> Option<&'static Field> {
    fields.iter().find(|field| same(field.name, name))
}

fn told(field: &Field) -> Value {
    let exact = field.name == "$ref" || field.is == As::Bytes;
    let mut it = Map::from_iter([
        ("name".to_owned(), json!(field.name)),
        ("description".to_owned(), json!(field.says)),
        ("multiValued".to_owned(), json!(field.many)),
        ("required".to_owned(), json!(field.needed)),
        ("caseExact".to_owned(), json!(exact)),
        (
            "mutability".to_owned(),
            json!(if field.ours { "readOnly" } else { "readWrite" }),
        ),
        ("returned".to_owned(), json!("default")),
        (
            "uniqueness".to_owned(),
            json!(if field.needed { "server" } else { "none" }),
        ),
    ]);
    let kind = match field.is {
        As::Text => "string",
        As::Flag => "boolean",
        As::Bytes => "binary",
        As::Link => {
            it.insert("referenceTypes".to_owned(), json!(["external", "uri"]));
            "reference"
        }
        As::Parts(parts) => {
            let parts: Vec<_> = parts.iter().map(told).collect();
            it.insert("subAttributes".to_owned(), json!(parts));
            "complex"
        }
    };
    it.insert("type".to_owned(), json!(kind));
    Value::Object(it)
}

pub(crate) fn all(at: &str) -> Vec<Value> {
    [
        (USER, "User", "A person", PERSON),
        (
            ENTERPRISE,
            "EnterpriseUser",
            "What the firm knows of him",
            AT_THE_FIRM,
        ),
        (GROUP, "Group", "A group of people", TEAM),
    ]
    .into_iter()
    .map(|(id, name, says, fields)| {
        json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Schema"],
            "id": id,
            "name": name,
            "description": says,
            "attributes": fields.iter().map(told).collect::<Vec<_>>(),
            "meta": {"resourceType": "Schema", "location": format!("{at}/Schemas/{id}")},
        })
    })
    .collect()
}

pub(crate) fn types(at: &str) -> Vec<Value> {
    [Of::Person, Of::Team]
        .into_iter()
        .map(|of| {
            let name = of.type_name();
            let beside = match of {
                Of::Person => vec![json!({"schema": ENTERPRISE, "required": false})],
                Of::Team => Vec::new(),
            };
            json!({
                "schemas": ["urn:ietf:params:scim:schemas:core:2.0:ResourceType"],
                "id": name,
                "name": name,
                "endpoint": format!("/{}", of.place()),
                "description": match of { Of::Person => "A person", Of::Team => "A group of people" },
                "schema": of.core(),
                "schemaExtensions": beside,
                "meta": {"resourceType": "ResourceType", "location": format!("{at}/ResourceTypes/{name}")},
            })
        })
        .collect()
}

pub(crate) fn abilities(at: &str, most: usize) -> Value {
    json!({
        "schemas": ["urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig"],
        "patch": {"supported": true},
        "bulk": {"supported": false, "maxOperations": 0, "maxPayloadSize": 0},
        "filter": {"supported": true, "maxResults": most},
        "changePassword": {"supported": false},
        "sort": {"supported": false},
        "etag": {"supported": false},
        "authenticationSchemes": [{
            "type": "oauthbearertoken",
            "name": "Bearer token",
            "description": "The key of the account of a program, in the header Authorization",
            "primary": true,
        }],
        "meta": {"resourceType": "ServiceProviderConfig", "location": format!("{at}/ServiceProviderConfig")},
    })
}
