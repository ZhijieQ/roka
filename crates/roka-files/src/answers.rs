//! What a store says when it does not do something, and what to change then.

use jiff::Timestamp;
use reqwest::{Method, StatusCode, header::HeaderMap};

use crate::address::Address;

const OFF: i64 = 5 * 60;

/// The text of the first element of this name, wherever it stands.
pub(crate) fn within<'a>(said: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = said.split_once(&format!("<{name}>"))?;
    let (text, _) = rest.split_once('<')?;
    (!text.trim().is_empty()).then(|| text.trim())
}

/// What a store answers, as rusty-s3 reads it: by the namespace of Amazon, which others leave out or write their own of.
pub(crate) fn as_amazon(said: &str) -> String {
    let begins = said
        .match_indices('<')
        .map(|(at, _)| at)
        .find(|at| !said[at + 1..].starts_with(['?', '!']));
    let Some(begins) = begins else {
        return said.to_owned();
    };
    let Some(ends) = said[begins..].find('>').map(|n| begins + n) else {
        return said.to_owned();
    };
    let root = &said[begins..ends];
    let name = root
        .split([' ', '\n', '\r', '\t', '/'])
        .next()
        .unwrap_or(root);
    let closes = if root.ends_with('/') { "/" } else { "" };
    format!(
        "{name} xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"{closes}{}",
        &said[ends..]
    )
}

/// How many seconds the clock of this machine is ahead of the store's, by the time its answer has.
fn ahead(headers: &HeaderMap, now: Timestamp) -> Option<i64> {
    let theirs = headers.get("date")?.to_str().ok()?;
    let theirs = jiff::fmt::rfc2822::parse(theirs).ok()?.timestamp();
    Some(now.as_second() - theirs.as_second())
}

/// The machine's own: what is signed for a store is signed by it.
#[allow(
    clippy::disallowed_methods,
    reason = "it is this clock that is looked at"
)]
fn now() -> Timestamp {
    Timestamp::now()
}

/// Why it was not done, for whoever looks after the system: what to change where that is known, and what the store said.
pub(crate) fn refused(
    of: &Address,
    how: &Method,
    status: StatusCode,
    headers: &HeaderMap,
    said: &str,
) -> String {
    let code = within(said, "Code").unwrap_or_default();
    let message = within(said, "Message").unwrap_or_default();
    let raw = format!("{status} {code} {message}");
    let raw: String = raw.trim_end().chars().take(300).collect();
    match change(of, how, status, headers, said, code) {
        Some(change) => format!("{change} (it said: {raw})"),
        None => raw,
    }
}

fn change(
    of: &Address,
    how: &Method,
    status: StatusCode,
    headers: &HeaderMap,
    said: &str,
    code: &str,
) -> Option<String> {
    let Address {
        name,
        host,
        in_host,
        ..
    } = of;
    let region = of.at.region();
    let refused = matches!(status.as_u16(), 400 | 401 | 403);
    if let Some(ahead) = ahead(headers, now()).filter(|n| refused && n.abs() >= OFF) {
        let minutes = ahead.abs() / 60;
        let how = if ahead > 0 { "fast" } else { "slow" };
        return Some(format!(
            "the clock of this machine is {minutes} minutes {how}: set it right, a store takes nothing signed at another time"
        ));
    }
    if matches!(
        code,
        "SecondLevelDomainForbidden"
            | "PathStyleDomainForbidden"
            | "VirtualHostDomainRequired"
            | "InvalidPathAccess"
    ) {
        return Some(if *in_host {
            "the store does not take this host for one of a bucket: write the host that its console shows for the bucket".to_owned()
        } else {
            format!(
                "the store takes a bucket only in the host: write {}://KEY:SECRET@{name}.{host}?bucket={name}&region={region}",
                of.at.base_url().scheme()
            )
        });
    }
    if code == "PublicEndpointForbidden" {
        return Some("Alibaba Cloud does not let accounts opened since 2025-03-20 reach a bucket in mainland China by its usual host from outside: tie a domain of your own to the bucket and write https://KEY:SECRET@DOMAIN?bucket=BUCKET&region=REGION, or use the -internal host from a machine of theirs".to_owned());
    }
    let there = within(said, "Endpoint").filter(|_| code != "NoSuchBucket");
    if status.is_redirection() || there.is_some() {
        let there = there.or_else(|| headers.get("x-amz-bucket-region")?.to_str().ok());
        return Some(match there {
            Some(there) => format!("the bucket {name} is not here but at {there}: write that host"),
            None => format!("the bucket {name} is in another region: write the host of that one"),
        });
    }
    let asked_region = || headers.get("x-amz-bucket-region")?.to_str().ok();
    let is_region = code.starts_with("Authorization") || code.contains("Region");
    if is_region {
        return Some(match within(said, "Region").or_else(asked_region) {
            Some(right) => format!(
                "the region is {right}, and {region} is written: put ?region={right} behind the address"
            ),
            None => format!(
                "the store does not go by the region {region}: put the one it has behind the address, as ?region="
            ),
        });
    }
    Some(match code {
        "NoSuchBucket" => format!(
            "there is no bucket {name} here: make it first, or write the host of the region it is in"
        ),
        "InvalidAccessKeyId" => "the store knows no such KEY".to_owned(),
        "SignatureDoesNotMatch" => format!(
            "the SECRET is not that of the KEY, or a sign in it is not written as it has to be (/ as %2F, @ as %40, : as %3A, % as %25), or the region is not {region}"
        ),
        "RequestTimeTooSkewed" => {
            "the clock of this machine is wrong: a store takes nothing signed at another time"
                .to_owned()
        }
        "AccessDenied" => format!(
            "the KEY may not do this ({how}) in the bucket {name}: give it reading, writing, listing and deleting there"
        ),
        _ => return None,
    })
}

/// Why the store was not reached, where that can be told.
pub(crate) fn not_reached(of: &Address, said: String) -> String {
    let Address {
        host,
        name,
        in_host,
        ..
    } = of;
    let lower = said.to_lowercase();
    let own = if *in_host {
        format!(
            "; a store of your own needs a name in the DNS and a certificate for {name}.{host}, or takes the bucket in the path: {host}/{name}"
        )
    } else {
        String::new()
    };
    let change = if lower.contains("dns") || lower.contains("lookup") {
        format!("no such host is known: is it written right?{own}")
    } else if lower.contains("certificate") {
        format!("its certificate is not one for this host that this machine trusts{own}")
    } else if lower.contains("refused") {
        "nothing answers there: is it running, and is this its port?".to_owned()
    } else {
        return said;
    };
    format!("{change} ({said})")
}

/// What came instead of the names in the bucket.
pub(crate) fn no_listing(of: &Address, said: &str) -> String {
    let Address {
        host,
        name,
        in_host,
        ..
    } = of;
    if *in_host && said.contains("<ListAllMyBucketsResult") {
        return format!(
            "the store takes this host for its own and not for one of the bucket {name}: write {}://KEY:SECRET@{host}/{name}, or have it take buckets in the host",
            of.at.base_url().scheme()
        );
    }
    "what answers there is no store that speaks S3: is it its console, or something before it?"
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(at: &str, status: u16, headers: &[(&'static str, &str)], said: &str) -> String {
        let of = crate::address::read(at).unwrap();
        let headers = headers.iter().map(|(name, value)| {
            let name = reqwest::header::HeaderName::from_static(name);
            (name, value.parse().unwrap())
        });
        let status = StatusCode::from_u16(status).unwrap();
        refused(&of, &Method::PUT, status, &headers.collect(), said)
    }

    #[test]
    fn what_the_stores_say_is_told_with_what_to_change() {
        let own = "https://KEY:hunter2@s3.example.com/files";
        for (at, status, said, right) in [
            (
                own,
                403,
                "<Error><Code>PathStyleDomainForbidden</Code><Message>no</Message></Error>",
                "write https://KEY:SECRET@files.s3.example.com?bucket=files&region=us-east-1",
            ),
            (
                "https://KEY:hunter2@files.oss-cn-hangzhou.aliyuncs.com",
                400,
                "<Error><Code>PublicEndpointForbidden</Code></Error>",
                "tie a domain of your own",
            ),
            (
                "https://KEY:hunter2@files.oss-cn-hangzhou.aliyuncs.com",
                403,
                "<Error><Code>AccessDenied</Code><Message>must be addressed using the specified endpoint</Message><Endpoint>oss-cn-beijing.aliyuncs.com</Endpoint></Error>",
                "not here but at oss-cn-beijing.aliyuncs.com",
            ),
            (
                own,
                400,
                "<Error><Code>AuthorizationQueryParametersError</Code><Region>eu-west-1</Region></Error>",
                "?region=eu-west-1",
            ),
            (
                own,
                404,
                "<Error><Code>NoSuchBucket</Code></Error>",
                "make it first",
            ),
            (
                own,
                403,
                "<Error><Code>InvalidAccessKeyId</Code></Error>",
                "no such KEY",
            ),
            (
                own,
                403,
                "<Error><Code>SignatureDoesNotMatch</Code></Error>",
                "as %2F",
            ),
            (
                own,
                403,
                "<Error><Code>AccessDenied</Code></Error>",
                "(PUT) in the bucket files",
            ),
            (own, 500, "<html>", "500 Internal Server Error"),
        ] {
            let is = told(at, status, &[], said);
            assert!(is.contains(right) && !is.contains("hunter2"), "{is}");
        }
        let slow = told(
            own,
            403,
            &[("date", "Tue, 01 Jan 2199 00:00:00 GMT")],
            "<Error><Code>AccessDenied</Code></Error>",
        );
        assert!(slow.contains("minutes slow"), "{slow}");
        let moved = told(own, 301, &[("x-amz-bucket-region", "eu-west-1")], "");
        assert!(moved.contains("eu-west-1"), "{moved}");
    }

    /// Some leave the namespace out, some write their own.
    #[test]
    fn the_names_in_a_bucket_are_read_whatever_the_store_calls_its_language() {
        for root in [
            "<ListBucketResult>",
            "<ListBucketResult xmlns=\"http://doc.oss-cn-hangzhou.aliyuncs.com\">",
            "<ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">",
        ] {
            let said = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{root}<Name>files</Name><Prefix/><MaxKeys>1</MaxKeys><IsTruncated>true</IsTruncated>\
                 <Contents><Key>a</Key><LastModified>2026-01-01T00:00:00.000Z</LastModified><ETag>\"5B3C\"</ETag><Type>Normal</Type><Size>5</Size><StorageClass>Standard</StorageClass></Contents>\
                 <NextContinuationToken>on</NextContinuationToken><KeyCount>1</KeyCount></ListBucketResult>"
            );
            let read = rusty_s3::actions::ListObjectsV2::parse_response(&as_amazon(&said));
            let read = read.unwrap_or_else(|e| panic!("{root}: {e}"));
            assert_eq!(read.contents.len(), 1);
            assert_eq!(read.contents[0].size, Some(5));
            assert_eq!(read.next_continuation_token.as_deref(), Some("on"));
        }
    }
}
