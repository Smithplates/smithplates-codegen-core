//! Read the same typed projections used by checked expressions.
use super::{Context, Data, Projection, Result, Term, Type, View, schema};
use serde_json::{Value, json};

/// Inspect the deck bindings with the same optional projection as
/// [`super::Interpreter::render_with`].
pub fn inspect_with(v: &View<'_>, projection: Option<Projection<'_>>) -> Result<Value> {
    let v = &Context {
        view: v,
        projection,
    };
    let bindings = schema::Bindings::new(v)?;
    let mut types = json!({});
    let mut values = json!({});
    let mut roots = schema::ROOTS.to_vec();
    if let Some(id) = v.subject {
        roots.extend([
            "subject",
            if v.shape(id)["type"] == "operation" {
                "operation"
            } else {
                "model"
            },
        ]);
    }
    if let Some(projection) = &v.projection {
        roots.push(projection.name);
    }
    for key in roots {
        let term = schema::root(bindings, key)?;
        types[key] = term.ty.label(false).into();
        values[key] = describe(v, term.ty, term.eval(v, &[])?)?;
    }
    Ok(json!({"types": types, "values": values}))
}

fn describe<'a>(v: &'a Context<'a>, ty: Type, value: Data<'a>) -> Result<Value> {
    use Type::*;
    match (ty, &value) {
        (Text, Data::Text(s)) => return Ok(json!(s.as_ref())),
        (Int, Data::Int(n)) => return Ok(json!(n)),
        (Bool, Data::Bool(b)) => return Ok(json!(b)),
        (Node, Data::Node(n)) => return Ok((**n).clone()),
        (Optional(_), Data::Optional(None)) => return Ok(Value::Null),
        (Optional(inner), Data::Optional(Some(item))) => {
            return describe(v, *inner, (**item).clone());
        }
        (List(inner), Data::List(items)) => {
            return items
                .iter()
                .map(|item| describe(v, *inner, item.clone()))
                .collect::<Result<Vec<_>>>()
                .map(Value::Array);
        }
        (Pair(left, right), Data::Pair(pair)) => {
            return Ok(Value::Array(vec![
                describe(v, *left, pair.0.clone())?,
                describe(v, *right, pair.1.clone())?,
            ]));
        }
        (Record(def), Data::Record(_)) => {
            return fields(v, ty, value, def.fields.iter().map(|&(key, _)| key));
        }
        _ => {}
    }
    // Service operations and models are already present at the top level.
    let keys: &[&str] = match ty {
        Service => &[
            "id",
            "namespace",
            "name",
            "documentation",
            "version",
            "errors",
            "tags",
            "traits",
        ],
        Operation => &[
            "id",
            "namespace",
            "name",
            "documentation",
            "tags",
            "input",
            "output",
            "errors",
            "traits",
        ],
        Model => &[
            "id",
            "namespace",
            "name",
            "documentation",
            "kind",
            "ty",
            "fields",
            "tags",
            "traits",
        ],
        Field => &[
            "name",
            "smithy_name",
            "wire",
            "target",
            "ty",
            "optional",
            "documentation",
            "traits",
        ],
        Trait => &["id", "namespace", "name", "value"],
        _ => return Err(format!("cannot inspect {ty:?}")),
    };
    fields(v, ty, value, keys.iter().copied())
}

fn fields<'a>(
    v: &'a Context<'a>,
    ty: Type,
    value: Data<'a>,
    keys: impl Iterator<Item = &'static str>,
) -> Result<Value> {
    let mut result = json!({});
    for key in keys {
        let parent = Term::new(ty, |_, locals| Ok(locals[0].clone()));
        let term = schema::property(parent, key, false)?;
        result[key] = describe(v, term.ty, term.eval(v, std::slice::from_ref(&value))?)?;
    }
    Ok(result)
}
