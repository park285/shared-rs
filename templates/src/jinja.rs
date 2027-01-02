use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use minijinja::syntax::SyntaxConfig;
use minijinja::value::Serde;
use minijinja::{AutoEscape, Environment, UndefinedBehavior};
use serde_json::Value;

use crate::error::Problem;

pub type Register = fn(&mut Environment<'_>);

pub fn new_environment(register: Option<Register>) -> Result<Environment<'static>, Problem> {
    let mut env = Environment::new();
    if let Some(register) = register {
        register(&mut env);
    }
    env.set_syntax(
        SyntaxConfig::builder()
            .keep_trailing_newline(true)
            .build()?,
    );
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_auto_escape_callback(|_| AutoEscape::None);
    env.set_fuel(Some(200_000));
    env.set_recursion_limit(64);
    Ok(env)
}

#[derive(Debug)]
pub struct Jinja {
    template_id: String,
    names: BTreeSet<String>,
}

impl Jinja {
    pub fn parse(
        env: &mut Environment<'static>,
        template_id: String,
        body: &str,
    ) -> crate::error::Parsed<Self> {
        env.add_template_owned(template_id.clone(), body.to_owned())?;
        let names: BTreeSet<_> = env
            .get_template(&template_id)?
            .undeclared_variables(false)
            .into_iter()
            .filter(|name| !env.globals().any(|(global, _)| name == global))
            .collect();
        Ok((
            Self {
                template_id,
                names: names.clone(),
            },
            names,
        ))
    }

    pub fn render(
        &self,
        env: &Environment<'static>,
        args: &Value,
        limit: usize,
    ) -> Result<String, Problem> {
        let context: BTreeMap<&str, &Value> = self
            .names
            .iter()
            .filter_map(|name| args.get(name).map(|value| (name.as_str(), value)))
            .collect();
        let mut output = Limited {
            data: Vec::new(),
            limit,
            exceeded: false,
        };
        let result = env
            .get_template(&self.template_id)?
            .render_captured_to(Serde(context), &mut output);
        if output.exceeded {
            return Err(Problem::TooLong);
        }
        result?;
        String::from_utf8(output.data).map_err(|_| Problem::Syntax)
    }
}

struct Limited {
    data: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.data.len() {
            self.exceeded = true;
            return Err(io::Error::other("output limit exceeded"));
        }
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
