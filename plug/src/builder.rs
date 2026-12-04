use crate::{
    dispatch::NoDispatch,
    layer_context::{ConstructLayer, ConstructLayerEx, LayerInfo},
    registry::Registry,
};
use std::{
    any::TypeId,
    collections::{HashMap, HashSet},
    fmt,
};


struct Pending<E, Err, Res>
{
    layer: LayerInfo<E, Err, Res>,
    deps: Vec<TypeId>,
}


type ProvideFn<E, Err, Res> = Box<dyn FnOnce(&Registry<E, Err, Res>)>;


/// Builds a [`Registry`] from layers and all of their dependencies.
///
/// Every layer is constructed exactly once, after all of its dependencies. Once all layers are
/// constructed, their `on_start` hooks run and their `spawn` threads start, in the same order.
/// Created by [`Registry::builder`].
///
/// # Examples
///
/// ```
/// use plug::prelude::*;
///
/// #[layer]
/// struct Db;
///
/// #[layer]
/// struct Users
/// {
///     db: Layer<Db>,
/// }
///
/// let reg: Registry = Registry::builder().with::<Users>().build().unwrap();
/// assert!(reg.contains::<Db>());
/// ```
pub struct RegistryBuilder<E = NoDispatch, Err = (), Res = ()>
{
    provided: Vec<ProvideFn<E, Err, Res>>,
    layers: Vec<Pending<E, Err, Res>>,
    collected: HashSet<TypeId>,
}


impl<E, Err, Res> RegistryBuilder<E, Err, Res>
where
    E: 'static,
    Err: 'static,
    Res: 'static,
{
    /// Creates an empty builder, same as [`Registry::builder`].
    pub fn new() -> Self
    {
        RegistryBuilder {
            provided: Vec::new(),
            layers: Vec::new(),
            collected: HashSet::new(),
        }
    }

    /// Inserts `value` before any layer is constructed.
    ///
    /// Provides values that are created outside of the registry, like handles to the UI. Layers
    /// receive them through fields marked with `#[provided]`.
    ///
    /// # Examples
    ///
    /// ```
    /// use plug::prelude::*;
    ///
    /// struct Config
    /// {
    ///     name: &'static str,
    /// }
    ///
    /// #[layer]
    /// struct Greeter
    /// {
    ///     #[provided]
    ///     config: Layer<Config>,
    ///     #[provided]
    ///     greeting: String,
    /// }
    ///
    /// let reg: Registry = Registry::builder()
    ///     .provide(Config { name: "Gwen" })
    ///     .provide(String::from("Hello"))
    ///     .with::<Greeter>()
    ///     .build()
    ///     .unwrap();
    ///
    /// let greeter = reg.require::<Greeter>();
    /// assert_eq!("Gwen", greeter.config.name);
    /// assert_eq!("Hello", greeter.greeting);
    /// ```
    pub fn provide<T>(mut self, value: T) -> Self
    where
        T: Send + Sync + 'static,
    {
        self.provided.push(Box::new(move |reg| {
            reg.insert(value);
        }));

        self
    }

    /// Adds the layer `L` and its dependencies.
    pub fn with<L: ConstructLayer<E, Err, Res>>(self) -> Self
    {
        self.with_info(L::info())
    }

    /// Adds the layer described by `info` and its dependencies.
    pub fn with_info(mut self, info: LayerInfo<E, Err, Res>) -> Self
    {
        self.collect(info);
        self
    }

    fn collect(&mut self, layer: LayerInfo<E, Err, Res>)
    {
        // Visiting every layer once keeps dependency cycles from recursing forever.
        if !self.collected.insert(layer.id())
        {
            return;
        }

        let deps = layer.deps();
        let mut dep_ids = Vec::new();
        for dep in &deps
        {
            dep_ids.push(dep.id());
        }

        self.layers.push(Pending {
            layer,
            deps: dep_ids,
        });

        for dep in deps
        {
            self.collect(dep);
        }
    }

    /// Constructs all added layers in dependency order.
    ///
    /// # Errors
    ///
    /// Returns a [`ResolveError`] if the dependencies of the layers form a cycle.
    pub fn build(self) -> Result<Registry<E, Err, Res>, ResolveError>
    {
        let reg = Registry::new();
        let mut pending = self.layers;
        let mut constructed = Vec::new();

        for provide in self.provided
        {
            provide(&reg);
        }

        while !pending.is_empty()
        {
            let Some(index) = pending
                .iter()
                .position(|Pending { deps, .. }| deps.is_empty())
            else
            {
                return Err(ResolveError::new(&pending));
            };

            let Pending { layer, .. } = pending.remove(index);

            for Pending { deps, .. } in &mut pending
            {
                deps.retain(|dep| *dep != layer.id());
            }

            layer.insert_into_reg(&reg);
            constructed.push(layer);
        }

        for layer in &constructed
        {
            layer.start(&reg);
        }

        Ok(reg)
    }
}


impl<E, Err, Res> Default for RegistryBuilder<E, Err, Res>
where
    E: 'static,
    Err: 'static,
    Res: 'static,
{
    fn default() -> Self
    {
        Self::new()
    }
}


/// The error returned when the dependencies of layers form a cycle.
///
/// # Examples
///
/// ```
/// use plug::prelude::*;
///
/// struct Selfish;
///
/// impl ConstructLayer for Selfish
/// {
///     fn construct(_reg: &Registry) -> Self
///     {
///         Selfish
///     }
///
///     fn deps() -> Vec<LayerInfo>
///     {
///         vec![Selfish::info()]
///     }
/// }
///
/// let err = Registry::builder().with::<Selfish>().build().err().unwrap();
/// assert_eq!(2, err.cycle().len());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveError
{
    cycle: Vec<&'static str>,
    unresolved: Vec<&'static str>,
}


impl ResolveError
{
    fn new<E, Err, Res>(unresolved: &[Pending<E, Err, Res>]) -> Self
    {
        let mut layers = HashMap::new();
        for Pending { layer, deps } in unresolved
        {
            layers.insert(layer.id(), (layer.name(), deps));
        }

        // Every unresolved layer has an unresolved dependency, so following them leads into a cycle.
        let mut path = vec![unresolved[0].layer.id()];

        let cycle = loop
        {
            let (_, deps) = layers[path.last().unwrap()];
            let next = *deps
                .iter()
                .find(|dep| layers.contains_key(dep))
                .expect("unresolved layer without unresolved dependencies");

            let Some(start) = path.iter().position(|id| *id == next)
            else
            {
                path.push(next);
                continue;
            };

            let mut cycle = Vec::new();
            for id in &path[start..]
            {
                cycle.push(layers[id].0);
            }
            cycle.push(layers[&next].0);
            break cycle;
        };

        let mut unresolved = Vec::new();
        for (name, _) in layers.values()
        {
            unresolved.push(*name);
        }
        unresolved.sort_unstable();

        Self { cycle, unresolved }
    }

    /// Returns the type names of the layers forming the cycle, the first one repeated at the end.
    pub fn cycle(&self) -> &[&'static str]
    {
        &self.cycle
    }

    /// Returns the sorted type names of all layers that could not be constructed.
    ///
    /// These are the layers of the cycle and all layers depending on them.
    pub fn unresolved(&self) -> &[&'static str]
    {
        &self.unresolved
    }
}


impl fmt::Display for ResolveError
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result
    {
        write!(
            f,
            "dependency cycle between layers: {}",
            self.cycle.join(" -> ")
        )
    }
}


impl std::error::Error for ResolveError {}
