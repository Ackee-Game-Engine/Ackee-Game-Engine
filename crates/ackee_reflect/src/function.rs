//! Descriptions of callable functions and events.

use std::fmt;

use crate::{PropertyValue, TypeDesc};

/// Function flags. The bit values are part of the C ABI (`ACKEE_FUNCTION_*`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FunctionFlags(pub u32);

impl FunctionFlags {
    /// Has no side effects (graphs may call it any number of times).
    pub const PURE: Self = Self(1 << 0);
    /// Shown as a node in visual scripts (Phase 10).
    pub const GRAPH_CALLABLE: Self = Self(1 << 1);
    /// Called by a client, runs on the server (Phase 9).
    pub const RPC_SERVER: Self = Self(1 << 2);
    /// Called by the server, runs on the owning client (Phase 9).
    pub const RPC_CLIENT: Self = Self(1 << 3);
    /// Called by the server, runs on every client (Phase 9).
    pub const RPC_MULTICAST: Self = Self(1 << 4);
    /// An RPC delivered reliably and in order (Phase 9).
    pub const RELIABLE: Self = Self(1 << 5);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for FunctionFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// A named parameter of a function or event.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamDesc {
    pub name: String,
    pub ty: TypeDesc,
}

/// A function that gameplay code, the engine, graphs or RPCs can call by name.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionDesc {
    pub name: String,
    pub flags: FunctionFlags,
    pub params: Vec<ParamDesc>,
    pub returns: Option<TypeDesc>,
}

impl FunctionDesc {
    /// Checks call arguments against the parameters.
    pub fn check_args(&self, args: &[PropertyValue]) -> Result<(), String> {
        check_params(&self.name, &self.params, args)
    }
}

/// Something that happened, announced by gameplay code with arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct EventDesc {
    pub name: String,
    pub params: Vec<ParamDesc>,
}

impl EventDesc {
    pub fn check_args(&self, args: &[PropertyValue]) -> Result<(), String> {
        check_params(&self.name, &self.params, args)
    }
}

fn check_params(name: &str, params: &[ParamDesc], args: &[PropertyValue]) -> Result<(), String> {
    if args.len() != params.len() {
        return Err(format!(
            "`{name}` takes {} argument(s), got {}",
            params.len(),
            args.len()
        ));
    }
    for (param, arg) in params.iter().zip(args) {
        if !arg.matches(&param.ty) {
            return Err(format!(
                "argument `{}` of `{name}` must be {}, got {}",
                param.name,
                param.ty,
                arg.kind()
            ));
        }
    }
    Ok(())
}

impl fmt::Display for FunctionDesc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}(", self.name)?;
        for (i, p) in self.params.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{}: {}", p.name, p.ty)?;
        }
        f.write_str(")")?;
        if let Some(returns) = &self.returns {
            write!(f, " -> {returns}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_checked() {
        let open = FunctionDesc {
            name: "open".into(),
            flags: FunctionFlags::GRAPH_CALLABLE,
            params: vec![ParamDesc {
                name: "speed".into(),
                ty: TypeDesc::F32,
            }],
            returns: Some(TypeDesc::Bool),
        };
        assert_eq!(open.to_string(), "open(speed: f32) -> bool");
        assert!(open.check_args(&[PropertyValue::F32(1.0)]).is_ok());
        assert!(open.check_args(&[]).is_err());
        assert!(open.check_args(&[PropertyValue::F64(1.0)]).is_err());
        assert!(open.flags.contains(FunctionFlags::GRAPH_CALLABLE));
        assert!(!open.flags.contains(FunctionFlags::PURE));
    }
}
