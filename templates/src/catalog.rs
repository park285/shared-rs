use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

use crate::simple::{Simple, identifier};
use crate::{
    Bundle, Engine, Entry, Error, Key, Message, Problem, RenderRequest, Scope, Spec, valid,
};

#[derive(Debug)]
pub struct Contract {
    id: String,
    specs: BTreeMap<Key, Spec>,
    paired_channels: bool,
    #[cfg(feature = "minijinja")]
    register: Option<crate::jinja::Register>,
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
            paired_channels: false,
            #[cfg(feature = "minijinja")]
            register: None,
        })
    }

    #[must_use]
    pub const fn require_channel_variants(mut self) -> Self {
        self.paired_channels = true;
        self
    }

    #[cfg(feature = "minijinja")]
    #[must_use]
    pub const fn with_jinja_filters(mut self, register: crate::jinja::Register) -> Self {
        self.register = Some(register);
        self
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
        let catalog = Catalog { bundle, compiled };
        if self.paired_channels {
            catalog.check_channels()?;
        }
        Ok(catalog)
    }

    fn compile(&self, entry: &Entry) -> Result<Template, Problem> {
        let spec = self.specs.get(&entry.key).ok_or(Problem::UnknownKey)?;
        if entry.body.len() > spec.max_source_bytes
            || (spec.engine == Engine::Literal && entry.body.len() > spec.max_output_bytes)
        {
            return Err(Problem::TooLong);
        }
        if !valid(&entry.body)
            || matches!(&entry.scope, Scope::Room(id) | Scope::Channel(id) if !valid(id))
        {
            return Err(Problem::InvalidEntry);
        }
        let (program, names) = Program::parse(
            spec.engine,
            &entry.body,
            #[cfg(feature = "minijinja")]
            self.register,
        )?;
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
        || !valid_engine(spec)
    {
        return Err(Problem::InvalidSpec);
    }
    Ok(())
}

const fn valid_engine(spec: &Spec) -> bool {
    match spec.engine {
        Engine::Simple => true,
        Engine::Literal => spec.required.is_empty() && spec.optional.is_empty(),
        #[cfg(feature = "minijinja")]
        Engine::MiniJinja => !spec.samples.is_empty(),
    }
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
    Literal(String),
    #[cfg(feature = "minijinja")]
    Jinja(Box<crate::jinja::Jinja>),
}

impl Program {
    fn parse(
        engine: Engine,
        body: &str,
        #[cfg(feature = "minijinja")] register: Option<crate::jinja::Register>,
    ) -> crate::Parsed<Self> {
        match engine {
            Engine::Simple => {
                let (simple, names) = Simple::parse(body)?;
                Ok((Self::Simple(simple), names))
            }
            Engine::Literal => Ok((Self::Literal(body.into()), BTreeSet::new())),
            #[cfg(feature = "minijinja")]
            Engine::MiniJinja => {
                let (jinja, names) = crate::jinja::Jinja::parse(body, register)?;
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
            Program::Literal(text) => Ok(text.clone()),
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
    fn check_channels(&self) -> Result<(), Error> {
        let mut groups = BTreeMap::new();
        for (key, scopes) in &self.compiled {
            let channels: BTreeSet<_> = scopes
                .keys()
                .filter(|scope| matches!(scope, Scope::Channel(_)))
                .collect();
            let group = (&key.name, &key.locale);
            if groups
                .get(&group)
                .is_some_and(|expected| *expected != channels)
            {
                return Err(key.error(Problem::ChannelVariants));
            }
            groups.insert(group, channels);
        }
        Ok(())
    }

    pub fn render_batch(&self, requests: &[RenderRequest]) -> Vec<Result<String, Error>> {
        requests
            .iter()
            .map(|request| self.render(&request.key, &request.scope, &request.args))
            .collect()
    }

    fn render(&self, key: &Key, scope: &Scope, args: &Value) -> Result<String, Error> {
        let scopes = self
            .compiled
            .get(key)
            .ok_or_else(|| key.error(Problem::UnknownKey))?;
        let template = scopes
            .get(scope)
            .or_else(|| scopes.get(&Scope::Global))
            .or_else(|| scopes.get(&Scope::Base))
            .ok_or_else(|| key.error(Problem::MissingBase))?;
        template.render(args).map_err(|problem| key.error(problem))
    }

    pub fn for_channel<'a>(&'a self, channel: &str, locale: &'a str, variant: &'a str) -> View<'a> {
        View {
            catalog: self,
            scope: Scope::Channel(channel.into()),
            locale,
            variant,
        }
    }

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
        self.catalog
            .render(&key, &self.scope, &serde_json::to_value(args)?)
    }
}
