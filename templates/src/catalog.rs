use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::simple::{Simple, identifier};
use crate::{Bundle, Engine, Entry, Error, Key, Message, Problem, Scope, Spec, valid};

#[derive(Debug)]
pub struct Contract {
    id: String,
    specs: BTreeMap<Key, Spec>,
}

impl Contract {
    pub fn new(id: &str, specs: impl IntoIterator<Item = Spec>) -> Result<Self, Error> {
        let mut map = BTreeMap::new();
        for spec in specs {
            let key = spec.key.clone();
            check_spec(&spec).map_err(|problem| key.error(problem))?;
            if map.insert(key.clone(), spec).is_some() {
                return Err(key.error(Problem::Duplicate));
            }
        }
        if !valid(id) || map.is_empty() {
            return Err(Error::Contract);
        }
        Ok(Self {
            id: id.into(),
            specs: map,
        })
    }

    pub fn specs(&self) -> impl Iterator<Item = &Spec> {
        self.specs.values()
    }

    pub fn validate(&self, mut bundle: Bundle) -> Result<Catalog, Error> {
        if bundle.contract_id != self.id || !valid(&bundle.id) || !valid(&bundle.defaults_ref) {
            return Err(Error::Bundle);
        }
        bundle.entries.sort_unstable();
        let mut compiled = BTreeMap::new();
        for entry in &bundle.entries {
            let key = &entry.key;
            let template = self.compile(entry).map_err(|problem| key.error(problem))?;
            let scopes = compiled.entry(key.clone()).or_insert_with(BTreeMap::new);
            if scopes.insert(entry.scope.clone(), template).is_some() {
                return Err(key.error(Problem::Duplicate));
            }
        }
        for key in self.specs.keys() {
            if !compiled
                .get(key)
                .is_some_and(|scopes| scopes.contains_key(&Scope::Base))
            {
                return Err(key.error(Problem::MissingBase));
            }
        }
        Ok(Catalog { bundle, compiled })
    }

    fn compile(&self, entry: &Entry) -> Result<Template, Problem> {
        let spec = self.specs.get(&entry.key).ok_or(Problem::UnknownKey)?;
        if entry.body.len() > spec.max_source_bytes {
            return Err(Problem::TooLong);
        }
        if !valid(&entry.body) || matches!(&entry.scope, Scope::Room(room) if !valid(room)) {
            return Err(Problem::InvalidEntry);
        }
        let (program, names) = Program::parse(spec.engine, &entry.body)?;
        if let Some(name) = names.iter().find(|name| !spec.allows(name)) {
            return Err(Problem::Unknown(name.clone()));
        }
        if let Some(name) = spec.required.difference(&names).next() {
            return Err(Problem::Omitted(name.clone()));
        }
        let template = Template {
            program,
            limit: spec.max_output_bytes,
        };
        if spec.engine == Engine::Simple && spec.samples.is_empty() {
            let empty = names
                .into_iter()
                .map(|name| (name, Value::String(String::new())))
                .collect();
            template.render(&empty)?;
        }
        for sample in &spec.samples {
            template.render(sample)?;
        }
        Ok(template)
    }
}

fn check_spec(spec: &Spec) -> Result<(), Problem> {
    let key = &spec.key;
    let valid_names = spec.required.is_disjoint(&spec.optional)
        && spec
            .required
            .union(&spec.optional)
            .all(|name| identifier(name));
    if ![&key.name, &key.locale, &key.variant]
        .into_iter()
        .all(|s| valid(s))
        || !valid_names
        || spec.max_source_bytes == 0
        || spec.max_output_bytes == 0
        || (spec.engine != Engine::Simple && spec.samples.is_empty())
    {
        return Err(Problem::InvalidSpec);
    }
    Ok(())
}

impl Key {
    fn error(&self, problem: Problem) -> Error {
        Error::Template {
            key: self.clone(),
            problem,
        }
    }
}

#[derive(Debug)]
enum Program {
    Simple(Simple),
    #[cfg(feature = "minijinja")]
    Jinja(Box<crate::jinja::Jinja>),
}

impl Program {
    fn parse(engine: Engine, body: &str) -> crate::Parsed<Self> {
        match engine {
            Engine::Simple => {
                let (simple, names) = Simple::parse(body)?;
                Ok((Self::Simple(simple), names))
            }
            #[cfg(feature = "minijinja")]
            Engine::MiniJinja => {
                let (jinja, names) = crate::jinja::Jinja::parse(body)?;
                Ok((Self::Jinja(Box::new(jinja)), names))
            }
        }
    }
}

#[derive(Debug)]
struct Template {
    program: Program,
    limit: usize,
}

impl Template {
    fn render(&self, args: &Value) -> Result<String, Problem> {
        match &self.program {
            Program::Simple(simple) => simple.render(args, self.limit),
            #[cfg(feature = "minijinja")]
            Program::Jinja(jinja) => jinja.render(args, self.limit),
        }
    }
}

#[derive(Debug)]
pub struct Catalog {
    bundle: Bundle,
    compiled: BTreeMap<Key, BTreeMap<Scope, Template>>,
}

impl Catalog {
    pub const fn bundle(&self) -> &Bundle {
        &self.bundle
    }

    pub fn for_room<'a>(&'a self, room: &str, locale: &'a str, variant: &'a str) -> View<'a> {
        View {
            catalog: self,
            scope: Scope::Room(room.into()),
            locale,
            variant,
        }
    }
}

#[derive(Debug)]
pub struct View<'a> {
    catalog: &'a Catalog,
    scope: Scope,
    locale: &'a str,
    variant: &'a str,
}

impl View<'_> {
    pub fn render<M: Message>(&self, message: &M) -> Result<String, Error> {
        self.render_key(M::KEY, message)
    }

    pub fn render_key(&self, name: &str, args: &impl Serialize) -> Result<String, Error> {
        let key = Key::new(name, self.locale, self.variant);
        let scopes = self
            .catalog
            .compiled
            .get(&key)
            .ok_or_else(|| key.error(Problem::UnknownKey))?;
        let template = scopes
            .get(&self.scope)
            .or_else(|| scopes.get(&Scope::Global))
            .or_else(|| scopes.get(&Scope::Base))
            .ok_or_else(|| key.error(Problem::MissingBase))?;
        template
            .render(&serde_json::to_value(args)?)
            .map_err(|problem| key.error(problem))
    }
}
