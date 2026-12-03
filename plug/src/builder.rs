use crate::{
    dispatch::NoDispatch,
    layer_context::LayerInfo,
    layer_context::{ConstructLayer, ConstructLayerEx},
    registry::Registry,
};
use std::{
    any::TypeId,
    collections::{HashMap, HashSet},
    fmt,
};


struct Ctx<E, Err, Res>
{
    layer: LayerInfo<E, Err, Res>,
    deps: Vec<TypeId>,
}


/// Builds a [`Registry`] by constructing layers together with all of their dependencies.
///
/// Created by [`Registry::builder`]. Every layer is constructed exactly once,
/// after all of its dependencies.
pub struct RegistryBuilder<E = NoDispatch, Err = (), Res = ()>
{
    /// Every layer that has to be constructed, each one exactly once
    layers: Vec<Ctx<E, Err, Res>>,
    collected: HashSet<TypeId>,
}


impl<E, Err, Res> RegistryBuilder<E, Err, Res>
where
    E: 'static,
    Err: 'static,
    Res: 'static,
{
    /// Creates an empty builder, same as [`Registry::builder`]
    pub fn new() -> Self
    {
        RegistryBuilder {
            layers: Vec::new(),
            collected: HashSet::new(),
        }
    }

    /// Adds the layer `L` (and its dependencies)
    pub fn with<L: ConstructLayer<E, Err, Res>>(self) -> Self
    {
        self.with_info(L::info())
    }

    /// Adds the layer described by `info` (and its dependencies)
    pub fn with_info(mut self, info: LayerInfo<E, Err, Res>) -> Self
    {
        self.collect_deps(info);
        self
    }

    /// Adds `layer` and all of its (transitive) dependencies.
    ///
    /// Every layer is only visited once, so dependency cycles do not recurse forever.
    fn collect_deps(&mut self, layer: LayerInfo<E, Err, Res>)
    {
        if !self.collected.insert(layer.id())
        {
            return;
        }

        let deps = layer.deps();

        self.layers.push(Ctx {
            deps: deps.iter().map(|dep| dep.id()).collect(),
            layer,
        });

        for dep in deps
        {
            self.collect_deps(dep);
        }
    }

    /// Constructs all added layers (and their dependencies) in dependency order.
    ///
    /// Fails if the dependencies of the layers form a cycle.
    pub fn build(self) -> Result<Registry<E, Err, Res>, ResolveError>
    {
        // This is not a very efficient algorithm, but it does not need to be because
        // it should only run at registry instantiation which is not performance critical.

        let reg = Registry::new();

        let mut clean_layers = self.layers;


        loop
        {
            let mut resolved = None;

            for (i, Ctx { deps, .. }) in clean_layers.iter().enumerate()
            {
                if deps.is_empty()
                {
                    resolved = Some(i);
                    break;
                }
            }

            match resolved
            {
                Some(index) =>
                {
                    // Remove the resolved layer from the other layers
                    let resolved_layer = clean_layers.remove(index).layer;
                    let dep = resolved_layer.id();

                    // Remove the resolved layer from the other layers dependencies
                    for Ctx { deps, .. } in &mut clean_layers
                    {
                        deps.retain(|e| *e != dep);
                    }

                    // Add the layer to the reg
                    resolved_layer.insert_into_reg(&reg);
                }

                None =>
                {
                    if clean_layers.is_empty()
                    {
                        return Ok(reg);
                    }

                    return Err(ResolveError::new(&clean_layers));
                }
            }
        }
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


/// The dependencies of some layers could not be resolved because they form a cycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolveError
{
    cycle: Vec<&'static str>,
    unresolved: Vec<&'static str>,
}


impl ResolveError
{
    /// Creates the error from the layers that could not be resolved.
    ///
    /// Every unresolved layer still has at least one unresolved dependency
    /// (otherwise it would have been resolved), so following dependencies
    /// from any of them always leads into a cycle.
    fn new<E, Err, Res>(unresolved: &[Ctx<E, Err, Res>]) -> Self
    {
        let layers = unresolved
            .iter()
            .map(|ctx| (ctx.layer.id(), (ctx.layer.name(), &ctx.deps)))
            .collect::<HashMap<_, _>>();

        let mut path = vec![unresolved[0].layer.id()];

        let cycle = loop
        {
            let (_, deps) = layers[path.last().unwrap()];
            let next = *deps
                .iter()
                .find(|dep| layers.contains_key(dep))
                .expect("unresolved layer without unresolved dependencies");

            if let Some(start) = path.iter().position(|id| *id == next)
            {
                break path[start..]
                    .iter()
                    .chain([&next])
                    .map(|id| layers[id].0)
                    .collect();
            }

            path.push(next);
        };

        let mut unresolved = layers.values().map(|(name, _)| *name).collect::<Vec<_>>();
        unresolved.sort_unstable();

        Self { cycle, unresolved }
    }

    /// The type names of the layers that form the cycle. The first layer is repeated at the end.
    pub fn cycle(&self) -> &[&'static str]
    {
        &self.cycle
    }

    /// The type names of all layers that could not be constructed
    /// (the cycle and everything depending on it).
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
