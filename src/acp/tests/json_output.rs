use super::*;

#[test]
fn json_output_returns_last_complete_value() {
    let cases: Vec<(&str, &str, Value)> = vec![
        ("single object", r#"{"ok":true}"#, json!({"ok": true})),
        (
            "single fenced object",
            "```json\n{\"ok\":true}\n```",
            json!({"ok": true}),
        ),
        (
            "two newline-separated objects",
            "{\"attempt\":1}\n{\"attempt\":2}",
            json!({"attempt": 2}),
        ),
        (
            "two identical objects",
            "{\"ok\":true}\n{\"ok\":true}",
            json!({"ok": true}),
        ),
        (
            "five progressively updated objects",
            "{\"step\":1}\n{\"step\":2}\n{\"step\":3}\n{\"step\":4}\n{\"step\":5}",
            json!({"step": 5}),
        ),
        (
            "multiple documents inside one fence",
            "```json\n{\"a\":1}\n{\"a\":2}\n```",
            json!({"a": 2}),
        ),
        (
            "CRLF documents",
            "{\"a\":1}\r\n{\"a\":2}\r\n",
            json!({"a": 2}),
        ),
        (
            "CRLF fence",
            "```json\r\n{\"a\":1}\r\n```\r\n",
            json!({"a": 1}),
        ),
        (
            "spaces tabs and blank lines",
            "\n \t\n{\"a\":1} \t\n\n\t{\"a\":2}\n ",
            json!({"a": 2}),
        ),
        ("adjacent objects", "{\"a\":1}{\"a\":2}", json!({"a": 2})),
        (
            "pretty printed strings with JSON punctuation",
            concat!(
                "{\"text\":\"first\"}\n{\n",
                "  \"text\": \"{braces} [brackets] \\\"quoted\\\" \\n escaped {}[]\"\n",
                "}"
            ),
            json!({"text": "{braces} [brackets] \"quoted\" \n escaped {}[]"}),
        ),
        (
            "multiple fenced blocks",
            "```json\n{\"a\":1}\n```\n```json\n{\"a\":2}\n```",
            json!({"a": 2}),
        ),
        ("tilde fence", "~~~json\n{\"a\":1}\n~~~", json!({"a": 1})),
        (
            "case-insensitive labels",
            "```JSON\n{\"a\":1}\n```\n~~~Json\n{\"a\":2}\n~~~",
            json!({"a": 2}),
        ),
        (
            "permitted indentation",
            " ```json\n{\"a\":1}\n  ```\n   ~~~json\n{\"a\":2}\n ~~~",
            json!({"a": 2}),
        ),
        (
            "flexible label spacing",
            "``` \t json \t\n{\"a\":1}\n```\t \n",
            json!({"a": 1}),
        ),
        (
            "longer closing run",
            "````json\n{\"a\":1}\n``````",
            json!({"a": 1}),
        ),
        (
            "closing run longer than opener",
            "```json\n{\"a\":1}\n`````",
            json!({"a": 1}),
        ),
        (
            "mixed unfenced fenced and unfenced",
            "{\"a\":1}\n```json\n{\"a\":2}\n```\n{\"a\":3}",
            json!({"a": 3}),
        ),
        (
            "mixed fenced then unfenced",
            "```json\n{\"a\":1}\n```\n{\"a\":2}",
            json!({"a": 2}),
        ),
        (
            "mixed unfenced then tilde fence",
            "{\"a\":1}\n~~~json\n{\"a\":2}\n~~~",
            json!({"a": 2}),
        ),
        (
            "empty fenced block after a value",
            "{\"a\":1}\n```json\n \t\n```",
            json!({"a": 1}),
        ),
        (
            "empty fenced block before a value",
            "```json\n\n```\n{\"a\":1}",
            json!({"a": 1}),
        ),
        (
            "empty fenced block between values",
            "{\"a\":1}\n```json\n```\n{\"a\":2}",
            json!({"a": 2}),
        ),
        (
            "last value may be any JSON value",
            "{\"a\":1}\n[2,3]",
            json!([2, 3]),
        ),
        (
            "fence-like characters in a JSON string",
            r#"{"code":"```json ~~~"}"#,
            json!({"code": "```json ~~~"}),
        ),
        (
            "fence lines in a JSON string value",
            "{\n  \"code\": \"```json\\n```\"\n}",
            json!({"code": "```json\n```"}),
        ),
    ];
    for (name, input, expected) in cases {
        assert_eq!(
            parse_json_output(input),
            Some(expected),
            "{name}: {input:?}"
        );
    }
}

#[test]
fn json_output_rejects_incomplete_or_malformed_output() {
    let quota = "⚠ Individual quota reached. Your quota will reset soon.";
    let cases: Vec<(&str, String)> = vec![
        ("empty text", String::new()),
        ("whitespace only", " \t\n".into()),
        ("all-empty fence", "```json\n \t\n```".into()),
        ("all-empty fences", "```json\n```\n~~~json\n\n~~~".into()),
        ("malformed first value", "{bad}\n{\"a\":1}".into()),
        (
            "malformed middle value",
            "{\"a\":1}\n{bad}\n{\"a\":2}".into(),
        ),
        ("malformed last value", "{\"a\":1}\n{\"a\":}".into()),
        ("truncated trailing value", "{\"a\":1}\n{\"a\":".into()),
        ("leading prose", "Here is the result: {\"a\":1}".into()),
        ("inner prose", "{\"a\":1}\nDone so far.\n{\"a\":2}".into()),
        ("trailing prose", "{\"a\":1}\nDone.".into()),
        (
            "prose before a fence",
            "Result:\n```json\n{\"a\":1}\n```".into(),
        ),
        (
            "prose after a fence",
            "```json\n{\"a\":1}\n```\nDone.".into(),
        ),
        (
            "prose between fences",
            "```json\n{\"a\":1}\n```\nnote\n```json\n{\"a\":2}\n```".into(),
        ),
        (
            "prose inside a fence",
            "```json\n{\"a\":1} note\n```".into(),
        ),
        ("prose-only fence", "```json\nnote\n```".into()),
        ("quota banner only", quota.into()),
        (
            "JSON followed by a quota banner",
            format!("{{\"a\":1}}\n{quota}"),
        ),
        ("unclosed fence", "```json\n{\"a\":1}\n".into()),
        (
            "mismatched closing marker",
            "```json\n{\"a\":1}\n~~~".into(),
        ),
        ("mismatched tilde opener", "~~~json\n{\"a\":1}\n```".into()),
        ("shortened closing run", "````json\n{\"a\":1}\n```".into()),
        ("unlabeled fence", "```\n{\"a\":1}\n```".into()),
        ("non-JSON fence label", "```text\n{\"a\":1}\n```".into()),
        ("jsonc fence label", "```jsonc\n{\"a\":1}\n```".into()),
        ("extra info string", "```json extra\n{\"a\":1}\n```".into()),
        (
            "four-space indented fence",
            "    ```json\n{\"a\":1}\n    ```".into(),
        ),
        (
            "closing fence with a label",
            "```json\n{\"a\":1}\n```json".into(),
        ),
    ];
    for (name, input) in cases {
        assert_eq!(parse_json_output(&input), None, "{name}: {input:?}");
    }
}
