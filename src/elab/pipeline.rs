//! Pipelines: their signatures as modules, their bodies by stage, stage
//! registers, and calls to them.

use std::collections::HashMap;

use num_bigint::BigInt;

use crate::ast;
use crate::ir::{NodeId, NodeKind};
use crate::lexer::Symbol;
use crate::source::Span;

use super::comb::Local;
use super::comptime::{Names, require};
use super::error::{ElabErrorKind, ElabResult, LatencyProblem, Limit, error};
use super::function::{body_end, order_arguments};
use super::generate::MAX_STEPS;
use super::instance::Callee;
use super::types::Ty;
use super::value::{Comptime, ConstType, admit};
use super::{Lowerer, Value};

/// The state of the pipeline whose body is being lowered.
pub(super) struct Pipeline {
    /// The declared result type.
    pub(super) returns: Ty,
    /// The stage of the code being lowered: the number of `stage;` statements run so far.
    stage: u32,
    /// The stage of each value that has one. Constants have none.
    stages: HashMap<NodeId, u32>,
    /// The stage registers of each value, by the stage each delays it into.
    delayed: HashMap<(NodeId, u32), NodeId>,
    /// The value each stage register delays.
    origins: HashMap<NodeId, NodeId>,
    /// The values of the enclosing `for` loops, outermost first.
    pub(super) iteration: Vec<BigInt>,
    /// The names of the parameters, which stage registers of their values take.
    inputs: Vec<Symbol>,
}

/// The module signature of pipeline `item`: an input per parameter and
/// one output, `out` or the first of `out_1`, `out_2`, ... no parameter has.
/// The body stays with the pipeline.
pub(super) fn pipeline_module(item: &ast::PipelineItem) -> ast::ModuleItem {
    let inputs = item
        .parameters
        .iter()
        .map(|param| ast::Port {
            docs: param.docs.clone(),
            attributes: Vec::new(),
            name: param.name.clone(),
            direction: None,
            ty: param.ty.clone(),
            span: param.span,
        })
        .collect();

    let taken = |name: &str| {
        item.parameters
            .iter()
            .any(|param| param.name.value.as_str() == name)
    };
    let output = std::iter::once("out".to_owned())
        .chain((1..).map(|count| format!("out_{count}")))
        .find(|name| !taken(name))
        .expect("some name is free");
    let ty = &item.return_type;
    let output = ast::Port {
        docs: None,
        attributes: Vec::new(),
        name: ast::Ident {
            value: Symbol::from(output.as_str()),
            span: ty.span,
        },
        direction: None,
        ty: ty.clone(),
        span: ty.span,
    };

    ast::ModuleItem {
        signature: ast::ModuleSignature {
            name: item.name.clone(),
            generics: item.generics.clone(),
            inputs,
            outputs: vec![output],
            domain: item.domain.clone(),
        },
        body: ast::Block {
            statements: Vec::new(),
            tail: None,
            span: item.body.span,
        },
    }
}

/// `item`'s latency, evaluated with `names`.
pub(super) fn latency(item: &ast::PipelineItem, names: Names) -> ElabResult<BigInt> {
    let value = require(&item.latency, names)?;
    match admit(value, &ConstType::Uint, None, item.latency.span, names)? {
        Comptime::Int(latency) => Ok(latency),
        _ => unreachable!("a `uint` is an integer"),
    }
}

impl<'a> Lowerer<'a, '_> {
    /// Lowers the body of pipeline `item`, with latency `latency` and
    /// parameters `inputs`, and drives the module's output with its value.
    pub(super) fn lower_pipeline(
        &mut self,
        item: &'a ast::PipelineItem,
        latency: &BigInt,
        inputs: &[Value],
    ) -> ElabResult<()> {
        let output = self.outputs[0].signal.wire;
        let mut pipeline = Pipeline {
            returns: output.ty,
            stage: 0,
            stages: HashMap::new(),
            delayed: HashMap::new(),
            origins: HashMap::new(),
            iteration: Vec::new(),
            inputs: item
                .parameters
                .iter()
                .map(|param| param.name.value.clone())
                .collect(),
        };
        for input in inputs {
            pipeline.stages.insert(input.node, 0);
        }
        self.pipeline = Some(pipeline);

        let mark = self.open_locals();
        for (param, input) in item.parameters.iter().zip(inputs) {
            self.check_local_name(&param.name)?;
            self.bind_local(param.name.value.clone(), Local::Value(*input));
        }
        let lets = self.local_lets.len();
        let value = self.run_body_in_scope(&item.body);
        self.settle_lets(lets);
        self.close_locals(mark);
        let value = value?;

        let stages = self.stage();
        if BigInt::from(stages) != *latency {
            let problem = LatencyProblem::Stages {
                pipeline: self.written.clone(),
                latency: latency.clone(),
                stages,
            };
            return Err(error(
                ElabErrorKind::LatencyMismatch(Box::new(problem)),
                item.latency.span,
            ));
        }

        let Some(value) = value else {
            let mismatch = ElabErrorKind::ReturnMismatch {
                function: self.written.clone(),
                returns: true,
            };
            return Err(error(mismatch, body_end(&item.body)));
        };
        if let Some(stage) = self.stage_of(value.node)
            && stage > stages
        {
            let problem = LatencyProblem::Late {
                pipeline: self.written.clone(),
                latency: stages,
                stage,
            };
            let tail = item
                .body
                .tail
                .as_ref()
                .expect("a body with a value has a tail");
            return Err(error(
                ElabErrorKind::LatencyMismatch(Box::new(problem)),
                tail.span,
            ));
        }
        let value = self.delay(value, stages);

        let slot = &mut self.outputs[0].signal;
        slot.drivers.whole = Some(item.body.span);
        self.nodes[output.node.0 as usize].kind = NodeKind::Wire { driver: value.node };
        Ok(())
    }

    /// Whether the code being lowered is a pipeline's own, outside the functions it calls.
    pub(super) fn in_pipeline(&self) -> bool {
        self.pipeline.is_some() && !self.isolated()
    }

    /// The stage of the code being lowered.
    fn stage(&self) -> u32 {
        self.pipeline.as_ref().map_or(0, |pipeline| pipeline.stage)
    }

    /// `stage;` at `span`: the next stage, in a pipeline's body or a generate
    /// construct in it, which `in_body` tells. Anywhere else it is an error.
    pub(super) fn run_stage(&mut self, span: Span, in_body: bool) -> ElabResult<()> {
        if !(in_body && self.in_pipeline()) {
            return Err(error(ElabErrorKind::StageOutsidePipeline, span));
        }
        let pipeline = self.pipeline.as_mut().expect("in a pipeline");
        pipeline.stage += 1;
        Ok(())
    }

    /// The stage of `node`, if it has one.
    fn stage_of(&self, node: NodeId) -> Option<u32> {
        let pipeline = self.pipeline.as_ref()?;
        pipeline.stages.get(&node).copied()
    }

    fn set_stage(&mut self, node: NodeId, stage: u32) {
        let pipeline = self.pipeline.as_mut().expect("in a pipeline");
        pipeline.stages.insert(node, stage);
    }

    /// `value` read in the current stage: in that stage, or in its own if that is later.
    pub(super) fn read_in_stage(&mut self, value: Value) -> Value {
        match self.pipeline.is_some() {
            true => self.delay(value, self.stage()),
            false => value,
        }
    }

    /// `value` delayed into `stage` through stage registers, if it is in
    /// an earlier one. A value without a stage is never delayed.
    fn delay(&mut self, value: Value, stage: u32) -> Value {
        Value {
            node: self.delay_node(value.node, stage),
            ty: value.ty,
        }
    }

    fn delay_node(&mut self, node: NodeId, stage: u32) -> NodeId {
        let Some(own) = self.stage_of(node) else {
            return node;
        };
        if own >= stage {
            return node;
        }
        // A stage register is delayed further along its value's chain.
        let pipeline = self.pipeline.as_ref().expect("in a pipeline");
        let value = pipeline.origins.get(&node).copied().unwrap_or(node);
        let from = self.stage_of(value).expect("a delayed value has a stage");
        let mut node = value;
        for into in from + 1..=stage {
            let pipeline = self.pipeline.as_ref().expect("in a pipeline");
            node = match pipeline.delayed.get(&(value, into)) {
                Some(&register) => register,
                None => {
                    let register = self.stage_register(value, node, into);
                    let pipeline = self.pipeline.as_mut().expect("in a pipeline");
                    pipeline.delayed.insert((value, into), register);
                    register
                }
            };
        }
        node
    }

    /// A stage register that delays `original`, read as `previous`, into
    /// `stage`. It is named after `original` if that has a name.
    fn stage_register(&mut self, original: NodeId, previous: NodeId, stage: u32) -> NodeId {
        let source = &self.nodes[original.0 as usize];
        let (width, span) = (source.width, source.span);
        let name = match source.kind {
            NodeKind::Input(port) => {
                let pipeline = self.pipeline.as_ref().expect("in a pipeline");
                Some(pipeline.inputs[port].clone())
            }
            _ => source.name.clone(),
        };
        let iteration = source.iteration.clone();
        let domain = self.default_domain();
        let register = self.push(
            NodeKind::Reg {
                domain,
                init: None,
                next: previous,
                reset: None,
            },
            width,
            span,
        );
        if let Some(name) = name {
            let node = &mut self.nodes[register.0 as usize];
            node.name = Some(Symbol::from(format!("{name}_s{stage}").as_str()));
            node.generated = true;
            node.iteration = iteration;
        }
        self.set_stage(register, stage);
        let pipeline = self.pipeline.as_mut().expect("in a pipeline");
        pipeline.origins.insert(register, original);
        self.assigned_next.insert(register, span);
        register
    }

    /// `kind` with every operand delayed into the latest stage among them,
    /// and that stage. Outside a pipeline, `kind` as it is.
    pub(super) fn align_operands(&mut self, kind: NodeKind) -> (NodeKind, Option<u32>) {
        if self.pipeline.is_none() {
            return (kind, None);
        }
        let Some(stage) = kind
            .operands()
            .filter_map(|operand| self.stage_of(operand))
            .max()
        else {
            return (kind, None);
        };

        let mut aligned: Vec<(NodeId, NodeId)> = Vec::new();
        for operand in kind.operands() {
            if self.stage_of(operand).is_some_and(|own| own < stage) {
                aligned.push((operand, self.delay_node(operand, stage)));
            }
        }
        let kind = kind.map_operands(|operand| {
            aligned
                .iter()
                .find(|(from, _)| *from == operand)
                .map_or(operand, |&(_, to)| to)
        });
        (kind, Some(stage))
    }

    /// `node` and the path of the code being lowered, each delayed into
    /// the latest stage among them, so that all come from the same inputs.
    pub(super) fn aligned_path(&mut self, node: NodeId) -> (NodeId, Vec<(NodeId, bool)>) {
        let mut path = self.path.clone();
        let nodes = std::iter::once(node).chain(path.iter().map(|&(condition, _)| condition));
        let Some(stage) = nodes.filter_map(|node| self.stage_of(node)).max() else {
            return (node, path);
        };
        for (condition, _) in &mut path {
            *condition = self.delay_node(*condition, stage);
        }
        (self.delay_node(node, stage), path)
    }

    /// Records `stage` as the stage of new node `node`.
    pub(super) fn record_stage(&mut self, node: NodeId, stage: Option<u32>) {
        if let Some(stage) = stage {
            self.set_stage(node, stage);
        }
    }

    /// `value` named `name` in a pipeline's body, as a module's `let` is.
    pub(super) fn name_in_pipeline(&mut self, value: Value, name: &Symbol, span: Span) -> Value {
        let wire = self.push_value(NodeKind::Wire { driver: value.node }, value.ty, span);
        let iteration = self
            .pipeline
            .as_ref()
            .expect("in a pipeline")
            .iteration
            .clone();
        let node = &mut self.nodes[wire.node.0 as usize];
        node.name = Some(name.clone());
        node.iteration = iteration;
        wire
    }

    /// The pipeline a call instantiates, if its callee names one.
    pub(super) fn pipeline_callee<'e>(&self, expr: &'e ast::Expr) -> Option<Callee<'e>>
    where
        'a: 'e,
    {
        self.item_callee(expr)
            .filter(|callee| self.elaborator.pipelines.contains_key(callee.key))
    }

    /// A call to a pipeline: an instance, whose result is the call's value.
    /// In a pipeline, its arguments are aligned and its result is `L`
    /// stages after them.
    pub(super) fn lower_pipeline_call(
        &mut self,
        callee: Callee<'_>,
        arguments: &[ast::Argument],
        span: Span,
        expected: Option<Ty>,
    ) -> ElabResult<Value> {
        if self.isolated() {
            return Err(error(ElabErrorKind::NotInFunction("call a pipeline"), span));
        }
        let item = self.elaborator.pipelines[callee.key];
        order_arguments(&item.name.value, &item.parameters, arguments, span)?;

        let index = self.instantiate_call(callee, arguments, span, expected)?;
        if self.pipeline.is_some() {
            self.align_call(index, span)?;
        }
        self.instance_value(index, callee.name.span)
    }

    /// Aligns the inputs of pipeline instance `index` to the latest of
    /// their stages and the current one, and puts its result `L` stages later.
    fn align_call(&mut self, index: usize, span: Span) -> ElabResult<()> {
        let instance = &self.instances[index];
        let latency = instance.signature.latency.as_ref();
        let latency = latency.expect("a pipeline's instance has a latency");
        // A body runs at most `MAX_STEPS` statements, so a larger latency
        // can't be its stage count.
        let latency = match u32::try_from(latency) {
            Ok(latency) if u64::from(latency) <= MAX_STEPS => latency,
            _ => {
                let limit = Limit::Steps(self.instance_name(index));
                return Err(error(ElabErrorKind::ElaborationLimit(limit), span));
            }
        };
        let (inputs, outputs) = (instance.inputs.clone(), instance.outputs.clone());
        let drivers: Vec<NodeId> = inputs
            .iter()
            .map(|&wire| match self.nodes[wire.0 as usize].kind {
                NodeKind::Wire { driver } => driver,
                _ => unreachable!("an instance input is a wire"),
            })
            .collect();

        let stage = drivers
            .iter()
            .filter_map(|&driver| self.stage_of(driver))
            .chain([self.stage()])
            .max()
            .expect("the current stage is a candidate");
        for (wire, driver) in inputs.into_iter().zip(drivers) {
            let driver = self.delay_node(driver, stage);
            self.nodes[wire.0 as usize].kind = NodeKind::Wire { driver };
            self.set_stage(wire, stage);
        }
        for output in outputs {
            self.set_stage(output, stage.saturating_add(latency));
        }
        Ok(())
    }
}
