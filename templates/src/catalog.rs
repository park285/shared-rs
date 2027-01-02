use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

use crate::simple::{Simple, identifier};
use crate::{
    error::{Error, Problem},
    key::{Key, Scope},
    model::{Bundle, Engine, Entry, Message, RenderRequest, Spec, valid},
};

trait KeyLookup {
    fn key_parts(&self) -> (&str, &str, &str);
}

impl KeyLookup for Key {
    fn key_parts(&self) -> (&str, &str, &str) {
        (&self.name, &self.locale, &self.variant)
    }
}

impl KeyLookup for (&str, &str, &str) {
    fn key_parts(&self) -> (&str, &str, &str) {
        *self
    }
}

impl<'a> Borrow<dyn KeyLookup + 'a> for Key {
    fn borrow(&self) -> &(dyn KeyLookup + 'a) {
        self
    }
}

impl PartialEq for dyn KeyLookup + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.key_parts() == other.key_parts()
    }
}

impl Eq for dyn KeyLookup + '_ {}

impl PartialOrd for dyn KeyLookup + '_ {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for dyn KeyLookup + '_ {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key_parts().cmp(&other.key_parts())
    }
}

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
            check_spec(&spec).map_err(|problem| spec.key.error(problem))?;
            if let Some(previous) = map.insert(spec.key.clone(), spec) {
                return Err(previous.key.error(Problem::Duplicate));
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
        #[cfg(feature = "minijinja")]
        let mut jinja_env: Option<minijinja::Environment<'static>> = None;
        for (index, entry) in bundle.entries.iter().enumerate() {
            let key = &entry.key;
            let template = self
                .compile(
                    entry,
                    index,
                    #[cfg(feature = "minijinja")]
                    &mut jinja_env,
                )
                .map_err(|problem| key.error(problem))?;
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
        let catalog = Catalog {
            bundle,
            compiled,
            #[cfg(feature = "minijinja")]
            jinja_env,
        };
        if self.paired_channels {
            catalog.check_channels()?;
        }
        Ok(catalog)
    }

    fn compile(
        &self,
        entry: &Entry,
        index: usize,
        #[cfg(feature = "minijinja")] jinja_env: &mut Option<minijinja::Environment<'static>>,
    ) -> Result<Template, Problem> {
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
            index,
            #[cfg(feature = "minijinja")]
            self.register,
            #[cfg(feature = "minijinja")]
            jinja_env,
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
            let empty: Value = names
                .into_iter()
                .map(|name| (name, Value::String(String::new())))
                .collect();
            template.render(
                #[cfg(feature = "minijinja")]
                jinja_env.as_ref(),
                &empty,
            )?;
        }
        for sample in &spec.samples {
            template.render(
                #[cfg(feature = "minijinja")]
                jinja_env.as_ref(),
                sample,
            )?;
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
        index: usize,
        #[cfg(feature = "minijinja")] register: Option<crate::jinja::Register>,
        #[cfg(feature = "minijinja")] jinja_env: &mut Option<minijinja::Environment<'static>>,
    ) -> crate::error::Parsed<Self> {
        match engine {
            Engine::Simple => {
                let _ = index;
                let (simple, names) = Simple::parse(body)?;
                Ok((Self::Simple(simple), names))
            }
            Engine::Literal => {
                let _ = index;
                Ok((Self::Literal(body.into()), BTreeSet::new()))
            }
            #[cfg(feature = "minijinja")]
            Engine::MiniJinja => {
                let env = match jinja_env {
                    Some(env) => env,
                    None => jinja_env.insert(crate::jinja::new_environment(register)?),
                };
                let (jinja, names) = crate::jinja::Jinja::parse(env, format!("t{index}"), body)?;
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
    fn render(
        &self,
        #[cfg(feature = "minijinja")] jinja_env: Option<&minijinja::Environment<'static>>,
        args: &Value,
    ) -> Result<String, Problem> {
        match &self.program {
            Program::Simple(simple) => simple.render(args, self.limit),
            Program::Literal(text) => Ok(text.clone()),
            #[cfg(feature = "minijinja")]
            Program::Jinja(jinja) => {
                let env = jinja_env.ok_or(Problem::Syntax)?;
                jinja.render(env, args, self.limit)
            }
        }
    }
}

#[derive(Debug)]
pub struct Catalog {
    bundle: Bundle,
    compiled: BTreeMap<Key, BTreeMap<Scope, Template>>,
    #[cfg(feature = "minijinja")]
    jinja_env: Option<minijinja::Environment<'static>>,
}

impl Catalog {
    fn check_channels(&self) -> Result<(), Error> {
        let mut previous = None;
        for (key, scopes) in &self.compiled {
            let group = (&key.name, &key.locale);
            let channels = scopes
                .keys()
                .filter(|scope| matches!(scope, Scope::Channel(_)));
            if let Some((last_group, expected)) = previous
                && last_group == group
                && !channels.clone().eq(expected)
            {
                return Err(key.error(Problem::ChannelVariants));
            }
            previous = Some((group, channels));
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
        self.render_parts((&key.name, &key.locale, &key.variant), scope, args)
    }

    fn render_parts(
        &self,
        parts: (&str, &str, &str),
        scope: &Scope,
        args: &Value,
    ) -> Result<String, Error> {
        let make_key = || Key::new(parts.0, parts.1, parts.2);
        let scopes = self
            .compiled
            .get(&parts as &dyn KeyLookup)
            .ok_or_else(|| make_key().error(Problem::UnknownKey))?;
        let template = scopes
            .get(scope)
            .or_else(|| scopes.get(&Scope::Global))
            .or_else(|| scopes.get(&Scope::Base))
            .ok_or_else(|| make_key().error(Problem::MissingBase))?;
        template
            .render(
                #[cfg(feature = "minijinja")]
                self.jinja_env.as_ref(),
                args,
            )
            .map_err(|problem| make_key().error(problem))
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
        self.catalog.render_parts(
            (name, self.locale, self.variant),
            &self.scope,
            &serde_json::to_value(args)?,
        )
    }
}
