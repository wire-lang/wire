use crate::ir::{Instance, Module, Node, NodeId, NodeKind, Output};

/// Each node's combinational operands. An instance output's operands are
/// the instance inputs its submodule's summary lists, so loops through
/// submodules are found without flattening.
pub fn dependencies(
    nodes: &[Node],
    instances: &[Instance],
    modules: &[Module],
) -> Vec<Vec<NodeId>> {
    nodes
        .iter()
        .map(|node| match node.kind {
            NodeKind::InstanceOutput { instance, port } => {
                let instance = &instances[instance.0 as usize];
                modules[instance.module.0 as usize].summary[port]
                    .iter()
                    .map(|&input| instance.inputs[input])
                    .collect()
            }
            kind => kind.operands().collect(),
        })
        .collect()
}

/// For each output, the inputs it reads combinationally, ascending.
pub fn summarize(
    nodes: &[Node],
    dependencies: &[Vec<NodeId>],
    outputs: &[Output],
) -> Vec<Vec<usize>> {
    outputs
        .iter()
        .map(|output| {
            let mut seen = vec![false; nodes.len()];
            let mut stack = vec![output.node()];
            let mut inputs = Vec::new();
            while let Some(id) = stack.pop() {
                let index = id.0 as usize;
                if std::mem::replace(&mut seen[index], true) {
                    continue;
                }
                if let NodeKind::Input(port) = nodes[index].kind {
                    inputs.push(port);
                }
                stack.extend(&dependencies[index]);
            }
            inputs.sort_unstable();
            inputs
        })
        .collect()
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
