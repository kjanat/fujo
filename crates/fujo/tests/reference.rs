#![cfg(all(feature = "regex", feature = "url", feature = "chrono"))]
use fujo::Value;
use fujo::arg;
use fujo::command;
use fujo::flag;
use fujo::parse::parse;
use fujo::resolve::ResolveOptions;
use fujo::resolve::resolve;
use fujo::schema::IndexedEnv;
use fujo::schema::Kind;
use fujo::schema::StdinBinding;
use fujo::value;
use serde_json::json;

fn schema(name: &str) -> fujo::Command {
    match name {
        "basic" => command("basic")
            .flag(
                flag::string("name")
                    .alias("n")
                    .env("NAME")
                    .config("app.name")
                    .default("default".into()),
            )
            .flag(
                flag::number("port")
                    .alias("p")
                    .env("PORT")
                    .config("app.port"),
            )
            .flag(flag::count("verbose").alias("v"))
            .flag(flag::boolean("force").alias("f").negatable().env("FORCE"))
            .flag(
                flag::enumeration("region", ["us", "eu"])
                    .env("REGION")
                    .config("app.region"),
            )
            .flag(
                flag::array("tag", value::string())
                    .separator(',')
                    .unique()
                    .env("TAGS"),
            )
            .flag(flag::key_value("define").alias("D").env("DEFINES"))
            .flag(flag::duration("timeout").env("TIMEOUT"))
            .flag(flag::bytes("size"))
            .flag(flag::date("date"))
            .flag(flag::url("url"))
            .flag(flag::string("outputPath"))
            .arg(arg::string("target").optional()),
        "required" => command("required")
            .flag(flag::string("token").required())
            .arg(arg::string("target")),
        "stdin" => command("stdin").flag(
            flag::string("text")
                .stdin()
                .env("TEXT")
                .default("default".into()),
        ),
        "list" => command("list").flag(flag::array("tag", value::string()).stdin().env("TAGS")),
        "trim" => command("trim").arg(arg::string("path").stdin_with({
            let mut v = StdinBinding::default();
            v.trim = true;
            v
        })),
        "arraysjson" => command("arraysjson").flag(
            flag::array("value", value::number())
                .env("VALUE")
                .config("value")
                .stdin()
                .split_env(fujo::schema::Split::Json)
                .split_stdin(fujo::schema::Split::Json),
        ),
        "entriesjson" => command("entriesjson").flag(
            flag::key_value_of("value", value::number())
                .default(Default::default())
                .env("VALUE")
                .config("value")
                .stdin()
                .split_env(fujo::schema::Split::Json)
                .split_stdin(fujo::schema::Split::Json),
        ),
        "bounds" => command("bounds")
            .flag(
                flag::number("port")
                    .integer()
                    .min(1.0)
                    .max(10.0)
                    .env("PORT"),
            )
            .flag(
                flag::string("name")
                    .non_empty()
                    .min_length(2)
                    .max_length(5)
                    .pattern("^[a-z]+$")
                    .env("NAME"),
            ),
        "rest" => command("rest").arg(arg::number("value").variadic()),
        "entriesrest" => command("entriesrest").arg(arg::key_value("value").variadic_entries()),
        "separated" => command("separated")
            .flag(
                flag::array("tag", value::string())
                    .separator(fujo::delimiter!("::"))
                    .env("TAGS")
                    .stdin()
                    .split_env(fujo::schema::Split::Delimiter(fujo::delimiter!("::")))
                    .split_stdin(fujo::schema::Split::Delimiter(fujo::delimiter!("::"))),
            )
            .arg(
                arg::string("value")
                    .variadic()
                    .default(Vec::new())
                    .separator(fujo::delimiter!(", ")),
            ),
        "spread" => command("spread")
            .flag(flag::array("path", value::string()).variadic().alias("p"))
            .flag(flag::boolean("color").separate_value().default(true))
            .flag(flag::string("grep").allow_hyphen_values())
            .flag(flag::boolean("dryRun").negatable())
            .flag(flag::number("level").allow_hyphen_values())
            .arg(arg::string("target").optional()),
        "environment" => command("environment")
            .flag(
                flag::string("host")
                    .env("HOST")
                    .env_empty_as_missing()
                    .config("host")
                    .default("localhost".into()),
            )
            .flag(flag::string("apiToken").env_derived())
            .flag(flag::string("home").env("HOME").env_absolute())
            .flag(
                flag::array("mirror", value::string())
                    .env_indexed(IndexedEnv::values("MIRROR_COUNT", "MIRROR_{index}"))
                    .env_empty_as_missing()
                    .config("mirrors"),
            )
            .flag(
                flag::array("weight", value::number())
                    .env_indexed(IndexedEnv::values("WEIGHT_COUNT", "WEIGHT_{index}")),
            ),
        _ => panic!("Unknown reference schema"),
    }
}
fn normalize(value: &mut Value, schema: &fujo::command::CommandSchema) {
    // DateTime's serde format uses +00:00; JavaScript serializes the same instant as Z.
    for input in schema.flags.iter().chain(&schema.args) {
        if input.kind == Kind::Date {
            let surface = if input.surface == fujo::schema::Surface::Flag {
                "flags"
            } else {
                "args"
            };
            if let Some(text) = value[surface][&input.name].as_str() {
                let text = text.replace("+00:00", "Z");
                value[surface][&input.name] =
                    json!(if text.ends_with('Z') && !text.contains('.') {
                        text.replace('Z', ".000Z")
                    } else {
                        text
                    });
            }
        }
    }
}
fn numeric_representation(value: &mut Value) {
    match value {
        Value::Number(number) => *value = json!(number.as_f64().unwrap()),
        Value::Array(values) => values.iter_mut().for_each(numeric_representation),
        Value::Object(values) => values.values_mut().for_each(numeric_representation),
        _ => {}
    }
}

#[test]
fn matches_typescript_resolution_and_error_contracts() {
    let document: Value = serde_json::from_str(include_str!("fixtures/reference.json")).unwrap();
    let mut failures = vec![];
    for (index, case) in document["fixtures"].as_array().unwrap().iter().enumerate() {
        let command = schema(case["schema"].as_str().unwrap());
        let argv: Vec<_> = case["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        let options = {
            let mut v = ResolveOptions::default();
            v.env = case["options"]["env"]
                .as_object()
                .map(|env| {
                    env.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
                        .collect()
                })
                .unwrap_or_default();
            v.config = case["options"]["config"].clone();
            v.stdin = case["options"]["stdinData"].as_str().map(str::to_owned);
            v.env_prefix = case["options"]["envPrefix"].as_str().map(str::to_owned);
            v
        };
        let result = parse(command.schema(), &argv, Default::default())
            .and_then(|parsed| resolve(command.schema(), &parsed, &options));
        let mut actual = match result {
            Ok(result) => {
                let mut values = result.json();
                normalize(&mut values, command.schema());
                values["sources"] = serde_json::to_value(&result.sources).unwrap();
                json!({"expected":values})
            }
            Err(error) => json!({"error":{"code":error.code,"exitCode":error.exit_code}}),
        };
        let mut expected = if case.get("error").is_some() {
            json!({"error":case["error"]})
        } else {
            json!({"expected":case["expected"]})
        };
        numeric_representation(&mut actual);
        numeric_representation(&mut expected);
        if actual != expected {
            failures.push(format!(
                "case {index}: {} {:?}\nexpected {expected}\nactual   {actual}",
                case["schema"], argv
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
