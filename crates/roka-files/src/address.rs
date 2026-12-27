//! How a bucket is written in a setting, and what is known of the stores many use: some take the bucket only in the host, some only in
//! the path.

use anyhow::{anyhow, bail, ensure};
use rusty_s3::{Bucket, Credentials, UrlStyle};
use url::Url;

/// One bucket, as its address says.
pub(crate) struct Address {
    pub at: Bucket,
    pub name: String,
    pub keys: Credentials,
    pub in_host: bool,
    /// Without the bucket: what stands behind it in the host, or before it in the path.
    pub host: String,
    /// The same of two addresses that lead to the same store.
    pub store: String,
    /// All parts of what goes in parts have to be of one size, the last aside.
    pub parts_alike: bool,
}

/// A store many use, and what is known of it before it is asked.
struct Known {
    name: &'static str,
    /// The first that fits counts.
    hosts: &'static [Host],
    only_in_host: bool,
    /// All parts of what goes in parts have to be of one size, the last aside.
    parts_alike: bool,
    /// Where no two buckets have one name.
    once: Once,
}

enum Once {
    Everywhere,
    InRegion,
    InHost,
}

/// A host without the bucket. `{region}` is any name, and the region; `{account}` is any name.
struct Host {
    is: &'static str,
    /// The region, where the host does not say it.
    region: Option<&'static str>,
    /// The one that speaks S3, where this one does not.
    instead: Option<&'static str>,
}

const fn host(is: &'static str) -> Host {
    Host {
        is,
        region: None,
        instead: None,
    }
}
const fn host_in(is: &'static str, region: &'static str) -> Host {
    Host {
        region: Some(region),
        ..host(is)
    }
}
const fn host_not(is: &'static str, instead: &'static str) -> Host {
    Host {
        instead: Some(instead),
        ..host(is)
    }
}

const KNOWN: &[Known] = &[
    Known {
        name: "Alibaba Cloud OSS",
        hosts: &[
            host("s3.oss-accelerate.aliyuncs.com"),
            host("oss-accelerate.aliyuncs.com"),
            host("s3.oss-accelerate-overseas.aliyuncs.com"),
            host("oss-accelerate-overseas.aliyuncs.com"),
            host_in("oss-cn-hzfinance.aliyuncs.com", "cn-hangzhou-finance"),
            host_in(
                "oss-cn-hzfinance-internal.aliyuncs.com",
                "cn-hangzhou-finance",
            ),
            host_in(
                "oss-cn-hzjbp-a-internal.aliyuncs.com",
                "cn-hangzhou-finance",
            ),
            host_in(
                "oss-cn-hzjbp-b-internal.aliyuncs.com",
                "cn-hangzhou-finance",
            ),
            host_in("oss-cn-szfinance.aliyuncs.com", "cn-shenzhen-finance-1"),
            host_in(
                "oss-cn-szfinance-internal.aliyuncs.com",
                "cn-shenzhen-finance-1",
            ),
            host_in(
                "cn-shanghai-finance.oss.aliyuncs.com",
                "cn-shanghai-finance-1",
            ),
            host_in(
                "cn-shenzhen-finance.oss.aliyuncs.com",
                "cn-shenzhen-finance-1",
            ),
            host("s3.oss-{region}-internal.aliyuncs.com"),
            host("s3.oss-{region}.aliyuncs.com"),
            host("oss-{region}-pub-internal.aliyuncs.com"),
            host("oss-{region}-pub.aliyuncs.com"),
            host("oss-{region}-internal.aliyuncs.com"),
            host("oss-{region}.aliyuncs.com"),
            host("{region}.oss.aliyuncs.com"),
        ],
        only_in_host: true,
        parts_alike: false,
        once: Once::Everywhere,
    },
    Known {
        name: "Tencent Cloud COS",
        hosts: &[
            host("cos.accelerate.myqcloud.com"),
            host("cos.{region}.myqcloud.com"),
        ],
        only_in_host: true,
        parts_alike: false,
        once: Once::InRegion,
    },
    Known {
        name: "Huawei Cloud OBS",
        hosts: &[host("obs.{region}.myhuaweicloud.com")],
        only_in_host: true,
        parts_alike: false,
        once: Once::Everywhere,
    },
    Known {
        name: "Volcengine TOS",
        hosts: &[
            host("tos-s3-{region}.volces.com"),
            host("tos-s3-{region}.ivolces.com"),
            host_not("tos-{region}.volces.com", "tos-s3-{region}.volces.com"),
            host_not("tos-{region}.ivolces.com", "tos-s3-{region}.ivolces.com"),
        ],
        only_in_host: true,
        parts_alike: false,
        once: Once::InRegion,
    },
    Known {
        name: "Amazon S3",
        hosts: &[
            host("s3.dualstack.{region}.amazonaws.com"),
            host("s3.{region}.amazonaws.com"),
            host("s3-fips.{region}.amazonaws.com"),
            host("s3.dualstack.{region}.amazonaws.com.cn"),
            host("s3.{region}.amazonaws.com.cn"),
            host_in("s3.amazonaws.com", "us-east-1"),
        ],
        only_in_host: false,
        parts_alike: false,
        once: Once::Everywhere,
    },
    Known {
        name: "Qiniu Kodo",
        hosts: &[host("s3.{region}.qiniucs.com")],
        only_in_host: false,
        parts_alike: false,
        once: Once::Everywhere,
    },
    Known {
        name: "Cloudflare R2",
        hosts: &[
            host_in("{account}.eu.r2.cloudflarestorage.com", "auto"),
            host_in("{account}.fedramp.r2.cloudflarestorage.com", "auto"),
            host_in("{account}.r2.cloudflarestorage.com", "auto"),
        ],
        only_in_host: false,
        parts_alike: true,
        once: Once::InHost,
    },
    Known {
        name: "Backblaze B2",
        hosts: &[host("s3.{region}.backblazeb2.com")],
        only_in_host: false,
        parts_alike: false,
        once: Once::Everywhere,
    },
];

/// A host of a store that is known, taken apart.
struct Seen {
    store: &'static Known,
    bucket: Option<String>,
    /// Without the bucket, and the one that speaks S3.
    host: String,
    region: Option<String>,
}

const REGION: &str = "{region}";
const ACCOUNT: &str = "{account}";

/// The region this host says, where it is one of these; none within: it says none.
fn fits(pattern: &str, host: &str) -> Option<Option<String>> {
    let (all, said) = (pattern.split('.'), host.split('.'));
    if all.clone().count() != said.clone().count() {
        return None;
    }
    let mut region = None;
    for (pattern, said) in all.zip(said) {
        if let Some((before, behind)) = pattern.split_once(REGION) {
            let is = said.strip_prefix(before)?.strip_suffix(behind)?;
            if is.is_empty() {
                return None;
            }
            region = Some(is.to_owned());
        } else if pattern != ACCOUNT && pattern != said {
            return None;
        }
    }
    Some(region)
}

fn seen(whole: &str) -> Option<Seen> {
    KNOWN.iter().find_map(|store| {
        store.hosts.iter().find_map(|one| {
            let labels: Vec<&str> = whole.split('.').collect();
            let begins = labels.len().checked_sub(one.is.split('.').count())?;
            let host = labels[begins..].join(".");
            let region = fits(one.is, &host)?;
            let bucket = labels[..begins].join(".");
            let right = one.instead.map(|right| {
                let region = region.as_deref().unwrap_or_default();
                right.replace(REGION, region)
            });
            Some(Seen {
                store,
                bucket: (!bucket.is_empty()).then_some(bucket),
                host: right.unwrap_or(host),
                region: region.or_else(|| one.region.map(str::to_owned)),
            })
        })
    })
}

fn whole(said: &str) -> Option<String> {
    let said = percent_encoding::percent_decode_str(said)
        .decode_utf8()
        .ok()?;
    (!said.is_empty()).then(|| said.into_owned())
}

/// Reads one. What is wrong is told without what was written: a password stands in it.
pub(crate) fn read(said: &str) -> anyhow::Result<Address> {
    let wrong = || {
        anyhow!(
            "files: not the address of a bucket such as https://KEY:SECRET@host/bucket, or https://KEY:SECRET@bucket.host where the store takes it in the host; within KEY and SECRET a / is written %2F, an @ %40, a : %3A"
        )
    };
    let mut at = Url::parse(said).map_err(|_| wrong())?;
    if !matches!(at.scheme(), "https" | "http") || at.fragment().is_some() {
        return Err(wrong());
    }
    let key = whole(at.username()).ok_or_else(wrong)?;
    let secret = at.password().and_then(whole).ok_or_else(wrong)?;
    let (mut region, mut called) = (None, None);
    for (name, value) in at.query_pairs() {
        let to = match &*name {
            "region" => &mut region,
            "bucket" => &mut called,
            _ => bail!("files: behind the ? of a bucket stand only region= and bucket="),
        };
        ensure!(
            to.is_none() && !value.is_empty(),
            "files: region= and bucket= each stand there once, with something behind them"
        );
        *to = Some(value.into_owned());
    }
    let path = at.path().trim_matches('/').to_owned();
    ensure!(
        !path.contains('/'),
        "files: behind the host stands the bucket and nothing else: a folder within it cannot be said"
    );
    at.set_query(None);
    at.set_path("/");
    let _ = (at.set_username(""), at.set_password(None));
    let (scheme, port) = (at.scheme().to_owned(), at.port());
    let port = port.map_or(String::new(), |port| format!(":{port}"));
    let written = |host: &str| format!("{scheme}://KEY:SECRET@{host}{port}");
    let is_name = |name: &str| {
        let fits = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_');
        name.bytes().all(fits)
    };
    for name in [&path, called.as_ref().unwrap_or(&path)] {
        ensure!(is_name(name), "files: no bucket has such a name");
    }

    let host = match at.host() {
        Some(url::Host::Domain(host)) => host.to_owned(),
        Some(_) => {
            ensure!(
                !path.is_empty() && called.is_none(),
                "files: with the number of a machine for a host, the bucket stands behind it: {}",
                written("1.2.3.4") + "/bucket"
            );
            let host = at.host_str().unwrap_or_default().to_owned();
            return behind(at, host, None, path, region, Credentials::new(key, secret));
        }
        None => return Err(wrong()),
    };
    let seen = seen(&host);
    let keys = Credentials::new(key, secret);
    if let Some(seen) = &seen {
        let house = seen.store.name;
        if let (Some(said), Some(is)) = (&region, &seen.region) {
            ensure!(
                said == is,
                "files: the region of this {house} is {is}: leave region= out"
            );
        }
        ensure!(
            region.is_some() || seen.region.is_some(),
            "files: the host does not say the region of this {house}: write ?region= behind it"
        );
        let name = match (path.is_empty(), &seen.bucket, &called) {
            (true, None, None) => bail!(
                "files: no bucket of {house} is said: write {}",
                written(&format!("BUCKET.{}", seen.host))
            ),
            (false, Some(_), _) | (false, _, Some(_)) => bail!(
                "files: the bucket is said twice, in the host or behind the ? and in the path: one is enough"
            ),
            (true, Some(there), Some(called)) if there != called => {
                bail!("files: the host says the bucket {there}, and bucket= another: leave it out")
            }
            (true, Some(there), _) => there.clone(),
            (true, None, Some(called)) => called.clone(),
            (false, None, None) => path.clone(),
        };
        let more = region.as_ref().filter(|_| seen.region.is_none());
        let more = more.map_or(String::new(), |region| format!("?region={region}"));
        let right = written(&format!("{name}.{}", seen.host)) + &more;
        let has_dot = scheme == "https" && name.contains('.');
        if has_dot && !path.is_empty() {
            ensure!(
                !seen.store.only_in_host,
                "files: {house} takes a bucket only in the host, where https does not go with a dot in its name: use another bucket"
            );
        } else if has_dot {
            let in_path = written(&seen.host) + "/" + &name + &more;
            bail!(
                "files: no certificate of {house} is for the host of a bucket with a dot in its name: write {in_path}, if it takes that, or use another bucket"
            );
        }
        let as_said =
            seen.bucket.as_deref() == Some(&name) && host == format!("{name}.{}", seen.host);
        if path.is_empty() || seen.store.only_in_host {
            ensure!(
                as_said,
                "files: {house} takes the bucket only in the host, and speaks S3 only there: write {right}"
            );
        }
    }
    if !path.is_empty() {
        ensure!(
            called.is_none(),
            "files: the bucket is said twice, in the path and behind the ?: one is enough"
        );
        return behind(at, host, seen, path, region, keys);
    }
    let name = seen
        .as_ref()
        .and_then(|seen| seen.bucket.clone())
        .or(called);
    let Some(name) = name else {
        bail!(
            "files: no bucket is said: write {}/BUCKET, or {}?bucket=BUCKET where the host is the bucket's own",
            written(&host),
            written(&host)
        );
    };
    let Some((first, rest)) = host.split_once('.') else {
        bail!(
            "files: this host cannot be a bucket's own: write {}/{name}",
            written(&host)
        );
    };
    let (first, rest) = (first.to_owned(), rest.to_owned());
    at.set_host(Some(&rest)).map_err(|_| wrong())?;
    let behind_it = host.strip_prefix(&format!("{name}.")).unwrap_or(&host);
    let store = store(seen.as_ref(), &format!("{behind_it}{port}"));
    let region = settled(seen.as_ref(), region);
    Ok(Address {
        host: format!("{behind_it}{port}"),
        parts_alike: is_alike(seen.as_ref()),
        at: Bucket::new(at, UrlStyle::VirtualHost, first, region).map_err(|_| wrong())?,
        name,
        keys,
        in_host: true,
        store,
    })
}

fn behind(
    at: Url,
    host: String,
    seen: Option<Seen>,
    name: String,
    region: Option<String>,
    keys: Credentials,
) -> anyhow::Result<Address> {
    let port = at.port().map_or(String::new(), |port| format!(":{port}"));
    let host = format!("{host}{port}");
    let region = settled(seen.as_ref(), region);
    Ok(Address {
        at: Bucket::new(at, UrlStyle::Path, name.clone(), region)
            .map_err(|_| anyhow!("files: not the address of a bucket"))?,
        name,
        keys,
        in_host: false,
        store: store(seen.as_ref(), &host),
        parts_alike: is_alike(seen.as_ref()),
        host,
    })
}

fn settled(seen: Option<&Seen>, said: Option<String>) -> String {
    let by_itself = seen.and_then(|seen| seen.region.clone());
    said.or(by_itself).unwrap_or_else(|| "us-east-1".to_owned())
}

fn is_alike(seen: Option<&Seen>) -> bool {
    seen.is_some_and(|seen| seen.store.parts_alike)
}

fn store(seen: Option<&Seen>, host: &str) -> String {
    let Some(seen) = seen else {
        return host.to_owned();
    };
    match (&seen.store.once, &seen.region) {
        (Once::Everywhere, _) => seen.store.name.to_owned(),
        (Once::InRegion, Some(region)) => format!("{} {region}", seen.store.name),
        _ => host.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(said: &str) -> (String, String, String) {
        let one =
            read(&format!("https://KEY:hunter2@{said}")).unwrap_or_else(|e| panic!("{said}: {e}"));
        let object = one.at.object_url("a").to_string();
        (object, one.name, one.at.region().to_owned())
    }
    fn no(said: &str) -> String {
        let wrong = read(said)
            .err()
            .unwrap_or_else(|| panic!("{said} is taken"));
        let wrong = wrong.to_string();
        assert!(
            wrong.starts_with("files: ") && !wrong.contains("hunter2"),
            "{wrong}"
        );
        wrong
    }

    #[test]
    fn the_address_says_where_the_bucket_is() {
        for (said, object, name, region) in [
            (
                "s3.example.com/files",
                "s3.example.com/files/a",
                "files",
                "us-east-1",
            ),
            (
                "s3.example.com:9000/files?region=here",
                "s3.example.com:9000/files/a",
                "files",
                "here",
            ),
            (
                "10.0.0.7:7070/files",
                "10.0.0.7:7070/files/a",
                "files",
                "us-east-1",
            ),
            (
                "store:7070/files",
                "store:7070/files/a",
                "files",
                "us-east-1",
            ),
            (
                "files.example.com?bucket=shop&region=cn-hangzhou",
                "files.example.com/a",
                "shop",
                "cn-hangzhou",
            ),
            (
                "shop.s3.oss-cn-hangzhou.aliyuncs.com",
                "shop.s3.oss-cn-hangzhou.aliyuncs.com/a",
                "shop",
                "cn-hangzhou",
            ),
            (
                "shop.oss-cn-hangzhou-internal.aliyuncs.com/",
                "shop.oss-cn-hangzhou-internal.aliyuncs.com/a",
                "shop",
                "cn-hangzhou",
            ),
            (
                "shop.cn-hangzhou.oss.aliyuncs.com",
                "shop.cn-hangzhou.oss.aliyuncs.com/a",
                "shop",
                "cn-hangzhou",
            ),
            (
                "shop.oss-cn-hzfinance.aliyuncs.com",
                "shop.oss-cn-hzfinance.aliyuncs.com/a",
                "shop",
                "cn-hangzhou-finance",
            ),
            (
                "shop-1250000000.cos.ap-guangzhou.myqcloud.com",
                "shop-1250000000.cos.ap-guangzhou.myqcloud.com/a",
                "shop-1250000000",
                "ap-guangzhou",
            ),
            (
                "shop.obs.cn-north-4.myhuaweicloud.com",
                "shop.obs.cn-north-4.myhuaweicloud.com/a",
                "shop",
                "cn-north-4",
            ),
            (
                "shop.tos-s3-cn-beijing.ivolces.com",
                "shop.tos-s3-cn-beijing.ivolces.com/a",
                "shop",
                "cn-beijing",
            ),
            (
                "shop.s3.cn-east-1.qiniucs.com",
                "shop.s3.cn-east-1.qiniucs.com/a",
                "shop",
                "cn-east-1",
            ),
            (
                "s3.cn-east-1.qiniucs.com/shop",
                "s3.cn-east-1.qiniucs.com/shop/a",
                "shop",
                "cn-east-1",
            ),
            (
                "0123abcd.eu.r2.cloudflarestorage.com/shop",
                "0123abcd.eu.r2.cloudflarestorage.com/shop/a",
                "shop",
                "auto",
            ),
            (
                "shop.0123abcd.r2.cloudflarestorage.com",
                "shop.0123abcd.r2.cloudflarestorage.com/a",
                "shop",
                "auto",
            ),
            (
                "s3.us-west-004.backblazeb2.com/shop",
                "s3.us-west-004.backblazeb2.com/shop/a",
                "shop",
                "us-west-004",
            ),
            (
                "shop.s3.eu-central-1.amazonaws.com",
                "shop.s3.eu-central-1.amazonaws.com/a",
                "shop",
                "eu-central-1",
            ),
            (
                "s3.dualstack.eu-central-1.amazonaws.com/shop.old",
                "s3.dualstack.eu-central-1.amazonaws.com/shop.old/a",
                "shop.old",
                "eu-central-1",
            ),
            (
                "s3.amazonaws.com/shop",
                "s3.amazonaws.com/shop/a",
                "shop",
                "us-east-1",
            ),
        ] {
            let expected = (
                format!("https://{object}"),
                name.to_owned(),
                region.to_owned(),
            );
            assert_eq!(at(said), expected, "{said}");
        }
    }

    #[test]
    fn what_a_store_does_not_take_is_said_with_what_to_write() {
        for (said, right) in [
            (
                "s3.oss-cn-hangzhou.aliyuncs.com/shop",
                "write https://KEY:SECRET@shop.s3.oss-cn-hangzhou.aliyuncs.com",
            ),
            (
                "oss-cn-hangzhou.aliyuncs.com?bucket=shop",
                "write https://KEY:SECRET@shop.oss-cn-hangzhou.aliyuncs.com",
            ),
            (
                "oss-cn-hangzhou.aliyuncs.com",
                "write https://KEY:SECRET@BUCKET.oss-cn-hangzhou.aliyuncs.com",
            ),
            (
                "oss-accelerate.aliyuncs.com/shop?region=cn-hangzhou",
                "write https://KEY:SECRET@shop.oss-accelerate.aliyuncs.com?region=cn-hangzhou",
            ),
            ("shop.oss-accelerate.aliyuncs.com", "write ?region="),
            (
                "cos.ap-guangzhou.myqcloud.com/shop-1250000000",
                "write https://KEY:SECRET@shop-1250000000.cos.ap-guangzhou.myqcloud.com",
            ),
            (
                "obs.cn-north-4.myhuaweicloud.com/shop",
                "write https://KEY:SECRET@shop.obs.cn-north-4.myhuaweicloud.com",
            ),
            (
                "shop.tos-cn-beijing.volces.com",
                "write https://KEY:SECRET@shop.tos-s3-cn-beijing.volces.com",
            ),
            (
                "tos-cn-beijing.volces.com/shop",
                "write https://KEY:SECRET@shop.tos-s3-cn-beijing.volces.com",
            ),
            (
                "shop.old.s3.eu-central-1.amazonaws.com",
                "write https://KEY:SECRET@s3.eu-central-1.amazonaws.com/shop.old",
            ),
            (
                "shop.oss-cn-hangzhou.aliyuncs.com?region=oss-cn-hangzhou",
                "is cn-hangzhou: leave region= out",
            ),
            (
                "shop.oss-cn-hangzhou.aliyuncs.com?bucket=files",
                "leave it out",
            ),
            ("shop.oss-cn-hangzhou.aliyuncs.com/shop", "said twice"),
            (
                "s3.example.com",
                "write https://KEY:SECRET@s3.example.com/BUCKET, or https://KEY:SECRET@s3.example.com?bucket=BUCKET",
            ),
            ("10.0.0.7:7070?bucket=files", "/bucket"),
            (
                "store:7070?bucket=files",
                "write https://KEY:SECRET@store:7070/files",
            ),
            (
                "s3.example.com/files/today",
                "a folder within it cannot be said",
            ),
            (
                "s3.example.com/files?regoin=here",
                "only region= and bucket=",
            ),
            ("s3.example.com/files?bucket=files", "said twice"),
        ] {
            let wrong = no(&format!("https://KEY:hunter2@{said}"));
            assert!(wrong.contains(right), "{said}: {wrong}");
        }
        for said in [
            "s3://KEY:hunter2@s3.example.com/files",
            "https://KEY@s3.example.com/files",
            "https://KEY:hunter2/3@s3.example.com/files",
        ] {
            assert!(no(said).contains("%2F"));
        }
    }
}
