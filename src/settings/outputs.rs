use super::{Field, Language, Value};

impl Language<'_> {
    pub fn outputs(
        &mut self,
        path: &str,
        target: &mut Value,
        extra: &[(&str, Field)],
        check: impl Fn(&mut Self, &str, &mut Value),
    ) {
        let Some(entries) = target
            .get_mut("outputs")
            .and_then(Value::as_array_mut)
            .filter(|entries| !entries.is_empty())
        else {
            self.errors
                .push(format!("{path} requires at least one entry in `outputs`"));
            return;
        };
        let mut schema = vec![
            ("services", Field::ARRAY),
            ("sourceOutputDir", Field::TEXT),
            ("testOutputDir", Field::TEXT),
            ("packageName", Field::TEXT),
        ];
        schema.extend_from_slice(extra);
        for (index, entry) in entries.iter_mut().enumerate() {
            let path = format!("{path}.outputs[{index}]");
            if !entry.is_object() {
                self.errors.push(format!("{path} must be an object"));
                continue;
            }
            self.fields(&path, entry, &schema);
            self.services(&path, entry);
            check(self, &path, entry);
            for key in ["sourceOutputDir", "testOutputDir"] {
                if entry[key].is_null() {
                    self.errors.push(format!("{path} requires `{key}`"));
                }
            }
        }
    }

    fn services(&mut self, path: &str, entry: &mut Value) {
        let Some(services) = entry.get_mut("services").and_then(Value::as_array_mut) else {
            return;
        };
        for (index, service) in services.iter().enumerate() {
            if !service.is_string() {
                self.errors
                    .push(format!("{path}.services[{index}] must be a string"));
            }
        }
        services.retain(|service| service != "");
        if services.is_empty() {
            entry.as_object_mut().unwrap().remove("services");
        }
    }
}
