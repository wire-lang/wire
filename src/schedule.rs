use std::collections::HashMap;

use crate::ir::{
    Domain, DomainId, Instance, Module, Node, NodeId, NodeKind, Output, ResetKind, Signal, Source,
    driver,
};

/// What a module's nodes connect to besides each other: its instances,
/// and the resets its extern instances source and its instances drive.
pub struct Wiring<'a> {
    pub instances: &'a [Instance],
    pub sources: &'a [Source],
    pub driven: &'a [(DomainId, NodeId)],
}

/// The combinational graph of a module.
pub struct Graph {
    /// Each node's combinational operands, then those of one extra node
    /// for each reset that the model of an extern instance drives.
    pub operands: Vec<Vec<NodeId>>,
    /// For each extra node, the index in `Wiring::sources` of its reset.
    pub modeled: Vec<usize>,
    /// The nodes that read reset ports of the module combinationally,
    /// each with their domains.
    ports: HashMap<NodeId, Vec<DomainId>>,
}

/// Each node's combinational operands. An instance output's operands are
/// the instance inputs its submodule's summary lists, so loops through
/// submodules are found without flattening. A register reads its async
/// reset, a `Reset` node its domain's reset, and an instance output the
/// resets its submodule's reset summary lists, from the node that drives
/// them here, if one does.
pub fn dependencies(
    nodes: &[Node],
    wiring: &Wiring,
    modules: &[Module],
    domains: &[Domain],
) -> Graph {
    let module = |instance: &Instance| &modules[instance.module.0 as usize];

    // Each extern-sourced reset that a model output drives, with the
    // instance and the model's output.
    let mut modeled = Vec::new();
    let mut models = Vec::new();
    for (index, source) in wiring.sources.iter().enumerate() {
        if source.clocking.signal != Signal::Reset {
            continue;
        }
        let instance = &wiring.instances[source.instance.0 as usize];
        let Some(model) = module(instance)
            .as_extern()
            .and_then(|definition| definition.model.as_ref())
        else {
            continue;
        };
        let replaced = &modules[model.module.0 as usize];
        let output = replaced
            .outputs
            .iter()
            .position(|output| output.reset && output.domain == source.clocking.domain);
        if let Some(output) = output {
            modeled.push(index);
            models.push((instance, model, replaced, output));
        }
    }

    let extra = |index: usize| NodeId((nodes.len() + index) as u32);
    let sourced = |domain: DomainId| {
        wiring.sources.iter().any(|source| {
            source.clocking.domain == domain && source.clocking.signal == Signal::Reset
        })
    };
    // The node here that holds `domain`'s reset, if one does.
    let reset_node = |domain: DomainId| {
        driver(wiring.driven, domain).or_else(|| {
            modeled
                .iter()
                .position(|&index| wiring.sources[index].clocking.domain == domain)
                .map(extra)
        })
    };
    let is_port = |domain: DomainId| driver(wiring.driven, domain).is_none() && !sourced(domain);
    let is_async = |domain: DomainId| {
        domains[domain.0 as usize]
            .reset
            .as_ref()
            .is_some_and(|reset| reset.kind == ResetKind::Async)
    };

    let mut ports: HashMap<NodeId, Vec<DomainId>> = HashMap::new();
    let mut read_resets = |id: NodeId, resets: &[DomainId], operands: &mut Vec<NodeId>| {
        for &domain in resets {
            match reset_node(domain) {
                Some(node) => operands.push(node),
                None if is_port(domain) => ports.entry(id).or_default().push(domain),
                None => {}
            }
        }
    };

    let mut operands: Vec<Vec<NodeId>> = Vec::with_capacity(nodes.len() + modeled.len());
    for (index, node) in nodes.iter().enumerate() {
        let id = NodeId(index as u32);
        let mut list: Vec<NodeId> = node.kind.operands().collect();
        match node.kind {
            NodeKind::InstanceOutput { instance, port } => {
                let instance = &wiring.instances[instance.0 as usize];
                let submodule = module(instance);
                list.extend(
                    submodule.summary[port]
                        .iter()
                        .map(|&input| instance.inputs[input]),
                );
                read_resets(id, &submodule.reset_summary[port], &mut list);
            }
            NodeKind::Reg {
                domain,
                init: Some(_),
                reset: None,
                ..
            } if is_async(domain) => read_resets(id, &[domain], &mut list),
            NodeKind::Reset(domain) => read_resets(id, &[domain], &mut list),
            _ => {}
        }
        operands.push(list);
    }

    for (index, (instance, model, replaced, output)) in models.into_iter().enumerate() {
        let id = extra(index);
        let reads = &replaced.summary[output];
        let mut list: Vec<NodeId> = (0..instance.inputs.len())
            .filter(|&input| reads.contains(&model.inputs[input]))
            .map(|input| instance.inputs[input])
            .collect();
        read_resets(id, &replaced.reset_summary[output], &mut list);
        operands.push(list);
    }

    Graph {
        operands,
        modeled,
        ports,
    }
}

/// For each output, the inputs it reads combinationally, and the domains
/// whose reset port it reads combinationally, each ascending.
pub fn summarize(
    nodes: &[Node],
    graph: &Graph,
    outputs: &[Output],
) -> (Vec<Vec<usize>>, Vec<Vec<DomainId>>) {
    outputs
        .iter()
        .map(|output| {
            let mut seen = vec![false; graph.operands.len()];
            let mut stack = vec![output.node()];
            let mut inputs = Vec::new();
            let mut resets = Vec::new();
            while let Some(id) = stack.pop() {
                let index = id.0 as usize;
                if std::mem::replace(&mut seen[index], true) {
                    continue;
                }
                if let Some(NodeKind::Input(port)) = nodes.get(index).map(|node| node.kind) {
                    inputs.push(port);
                }
                if let Some(domains) = graph.ports.get(&id) {
                    resets.extend(domains);
                }
                stack.extend(&graph.operands[index]);
            }
            inputs.sort_unstable();
            resets.sort_unstable();
            resets.dedup();
            (inputs, resets)
        })
        .unzip()
}

/// Orders nodes so each one comes after its `dependencies`. If there is a
/// combinational loop, returns one loop instead, in data-flow order.
pub fn schedule(dependencies: &[Vec<NodeId>]) -> Result<Vec<NodeId>, Vec<NodeId>> {
    const UNVISITED: u32 = u32::MAX;

    let count = dependencies.len();
    let mut index = vec![UNVISITED; count];
    let mut lowlink = vec![0; count];
    let mut on_stack = vec![false; count];
    let mut stack = Vec::new();
    let mut next_index = 0;
    let mut order = Vec::with_capacity(count);

    for root in 0..count {
        if index[root] != UNVISITED {
            continue;
        }

        let mut frames = vec![(root, 0_usize)];
        index[root] = next_index;
        lowlink[root] = next_index;
        next_index += 1;
        stack.push(root);
        on_stack[root] = true;

        while let Some(&(node, position)) = frames.last() {
            match dependencies[node].get(position).copied() {
                Some(operand) => {
                    frames.last_mut().unwrap().1 += 1;
                    let operand = operand.0 as usize;

                    if index[operand] == UNVISITED {
                        index[operand] = next_index;
                        lowlink[operand] = next_index;
                        next_index += 1;
                        stack.push(operand);
                        on_stack[operand] = true;
                        frames.push((operand, 0));
                    } else if on_stack[operand] {
                        lowlink[node] = lowlink[node].min(index[operand]);
                    }
                }
                None => {
                    frames.pop();
                    if let Some(&(parent, _)) = frames.last() {
                        lowlink[parent] = lowlink[parent].min(lowlink[node]);
                    }

                    if lowlink[node] != index[node] {
                        continue;
                    }

                    let mut component = Vec::new();
                    loop {
                        let member = stack.pop().unwrap();
                        on_stack[member] = false;
                        component.push(NodeId(member as u32));
                        if member == node {
                            break;
                        }
                    }

                    let reads_itself = dependencies[node]
                        .iter()
                        .any(|operand| operand.0 as usize == node);
                    if component.len() > 1 || reads_itself {
                        return Err(find_cycle(dependencies, &component));
                    }

                    order.push(NodeId(node as u32));
                }
            }
        }
    }

    Ok(order)
}

fn find_cycle(dependencies: &[Vec<NodeId>], component: &[NodeId]) -> Vec<NodeId> {
    let mut path = vec![component[0]];

    loop {
        let current = *path.last().unwrap();
        let next = dependencies[current.0 as usize]
            .iter()
            .copied()
            .find(|operand| component.contains(operand))
            .expect("every node in a loop reads another node in it");

        if let Some(position) = path.iter().position(|&id| id == next) {
            let mut cycle = path.split_off(position);
            cycle.reverse();
            return cycle;
        }

        path.push(next);
    }
}
