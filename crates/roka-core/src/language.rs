//! The languages people have, by their tags.

/// What a language tag of a person's choice may be: `zh`, `en-GB`, `zh-Hant-TW`.
pub fn is_language(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 35
        && tag.split('-').all(|part| {
            (1..=8).contains(&part.len()) && part.chars().all(|c| c.is_ascii_alphanumeric())
        })
}

/// The languages a request asks for, best first: `Accept-Language: zh-CN,zh;q=0.9,en;q=0.8`.
pub fn asked(header: &str) -> Vec<String> {
    let mut all: Vec<(f32, usize, String)> = header
        .split(',')
        .take(10)
        .enumerate()
        .filter_map(|(nth, one)| {
            let mut parts = one.split(';');
            let tag = parts.next()?.trim();
            let weight = parts
                .find_map(|p| p.trim().strip_prefix("q="))
                .map_or(Some(1.0), |q| q.parse::<f32>().ok())?;
            (is_language(tag) && weight > 0.0).then(|| (weight, nth, tag.to_owned()))
        })
        .collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    all.into_iter().map(|(_, _, tag)| tag).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_a_request_asks_for() {
        assert_eq!(
            asked("en;q=0.8, zh-CN,zh;q=0.9, *;q=0.5, x;q=0"),
            ["zh-CN", "zh", "en"]
        );
        assert!(asked("<script>").is_empty());
        assert!(is_language("zh-Hant-TW") && !is_language("zh_CN") && !is_language(""));
    }
}
