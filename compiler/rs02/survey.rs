// Compiled only into the disposable survey backend. Keep type names out of
// the shape key so unrelated monomorphizations can share a group.
use rustc_middle::ty;
use rustc_target::callconv::{ArgAbi, PassMode};
type Arg<'a> = ArgAbi<'a, ty::Ty<'a>>;

pub(super) fn event(fields: &[&str]) {
    eprintln!(
        "ANKA_SURVEY\t{}",
        fields
            .iter()
            .map(|s| s.replace(['\t', '\r', '\n'], " "))
            .collect::<Vec<_>>()
            .join("\t")
    );
}

fn shape(a: &Arg<'_>) -> String {
    use rustc_abi::BackendRepr::*;
    let mode = match &a.mode {
        PassMode::Ignore => "Ignore".into(),
        PassMode::Direct(_) => "Direct".into(),
        PassMode::Pair(..) => "Pair".into(),
        PassMode::Indirect {
            meta_attrs,
            on_stack,
            ..
        } => format!("Indirect(meta={},stack={on_stack})", meta_attrs.is_some()),
        PassMode::Cast { pad_i32, cast } => format!("Cast(pad={pad_i32},{cast:?})"),
    };
    let repr = match a.layout.backend_repr {
        Scalar(x) => format!("Scalar({:?})", x.primitive()),
        ScalarPair(x, y) => format!("ScalarPair({:?},{:?})", x.primitive(), y.primitive()),
        Memory { sized } => format!("Memory(sized={sized})"),
        SimdVector { element, count } => format!("SimdVector({:?},{count})", element.primitive()),
        ScalableVector { element, count } => {
            format!("ScalableVector({:?},{count})", element.primitive())
        }
    };
    format!(
        "{mode}/{repr}/{}@{}",
        a.layout.size.bytes(),
        a.layout.align.abi.bytes()
    )
}

pub(super) fn signature<'a>(
    phase: &str,
    reason: &str,
    item: ty::Instance<'a>,
    conv: rustc_abi::CanonAbi,
    hidden: bool,
    args: &[Arg<'a>],
    ret: &Arg<'a>,
) {
    let inputs = args.iter().map(shape).collect::<Vec<_>>().join(", ");
    let types = args
        .iter()
        .map(|a| a.layout.ty.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let caller = if hidden { " +caller_location" } else { "" };
    event(&[
        phase,
        reason,
        &item.to_string(),
        &format!("{conv:?} ({inputs}){caller} -> {}", shape(ret)),
        &types,
        &ret.layout.ty.to_string(),
    ]);
}
