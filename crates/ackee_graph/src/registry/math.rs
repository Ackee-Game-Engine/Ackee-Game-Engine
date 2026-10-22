//! Math, logic, string, entity and conversion nodes, generated for every reflection v2 type
//! they apply to.
//!
//! Keys are `math.<Op>.<type>` (`math.Add.f32`, `math.Cross.vec3`), `logic.<Op>`,
//! `string.<Op>` and `string.From.<type>`, `entity.<Op>` and `convert.<from>.<to>`.

use ackee_reflect::{PropertyValue, TypeDesc};

use super::{Accepts, NodeDef, NodeKind, NodeOp, PinDef, PinDir, PinKind, Wildcard};

/// A math operation. Which types it applies to is part of the key; the VM implements each
/// with the operation order of glam and the C++ SDK.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MathFn {
    Add,
    Subtract,
    Multiply,
    Divide,
    /// The remainder with the sign of the dividend (`%` in Rust and C++).
    Modulo,
    Min,
    Max,
    Clamp,
    Abs,
    Negate,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Atan2,
    Sqrt,
    Pow,
    Exp,
    Ln,
    Floor,
    Ceil,
    Round,
    /// Degrees to radians (`f32::to_radians`).
    ToRadians,
    /// Radians to degrees (`f32::to_degrees`).
    ToDegrees,
    Lerp,
    /// A vector or color times a scalar.
    Scale,
    Dot,
    Cross,
    Length,
    LengthSquared,
    Distance,
    Normalize,
    /// A vector, color or quaternion from its components.
    Make,
    /// A vector, color or quaternion's components.
    Break,
    /// A quaternion rotating a vector.
    Rotate,
    /// A rotation about the X, Y or Z axis (`Quat::from_rotation_x`, `_y`, `_z`).
    RotationX,
    RotationY,
    RotationZ,
    /// The rotation that points -Z from `Eye` at `Target` with `Up` above, as
    /// `Transform::looking_at` in the SDKs.
    LookAt,
    Inverse,
    Slerp,
    FromAxisAngle,
    Identity,
    TransformPoint,
    TransformVector,
    /// A matrix from translation, rotation and scale.
    Compose,
    And,
    Or,
    Xor,
    Not,
    Append,
    StringLength,
    Contains,
    ToString,
    IsValid,
    /// An easing curve at a progress: `(Alpha: f32, Ease: Ease) -> f32`, the curves the SDKs
    /// have (`ackee_core::ease`), byte for byte.
    Ease,
    /// Array operations (Phase 37a, the `arrays` module): each answers a new array, or an
    /// element, length or index; an index out of range is an error, as Rust's is.
    ArrayGet,
    ArraySet,
    ArrayLength,
    ArrayIsEmpty,
    ArrayLast,
    ArrayAdd,
    ArrayInsert,
    ArrayRemoveAt,
    /// Every element equal to the item, removed.
    ArrayRemoveItem,
    ArrayClear,
    /// The first index of an equal element, or -1.
    ArrayFind,
    ArrayContains,
    /// Fisher-Yates driven by SplitMix64 from the seed, the same order on every machine.
    ArrayShuffle,
    /// A stable sort of numbers (of one kind) or strings.
    ArraySort,
    /// Phase 37c, the gameplay maths of `ackee_core::mathf` that both SDKs carry: -1, 0 or 1.
    Sign,
    Frac,
    /// Into `[Min, Max)`.
    Wrap,
    MapRange,
    MapRangeClamped,
    InRange,
    NearlyEqual,
    SmoothStep,
    Step,
    /// To any base (`Log`) or base 2 (`Log2`); the platform's logarithm.
    Log,
    Log2,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    /// Shifts by the `Shift` pin modulo the width, as `wrapping_shl` does.
    ShiftLeft,
    /// Arithmetic for signed types, logical for unsigned ones.
    ShiftRight,
    /// Toward a target independently of the frame rate (`mathf::interp_to`).
    InterpTo,
    Reflect,
    Project,
    ProjectOnPlane,
    /// The angle between two vectors, in radians.
    Angle,
    ClampLength,
    RotateAround,
    /// A rotation from `[pitch, yaw, roll]` in radians (`EulerRot::YXZ`), and back.
    FromEuler,
    ToEuler,
    /// Where a rotation points -Z, +X and +Y.
    Forward,
    Right,
    Up,
    /// The rotation that looks from `From` toward `To` with +Y up (`LookAt` with a fixed up).
    FindLookAt,
    /// Draws from a graph-owned stream (`random.*` nodes): the first operand is the stream's
    /// state, and the instruction's second output its next state.
    RandomInt,
    RandomFloat,
    RandomBool,
    RandomUnitVector,
    RandomPointInBox,
    /// Phase 37d, the text helpers of `ackee_core::strings`: positions count characters.
    Substring,
    Split,
    Join,
    Replace,
    Find,
    /// ASCII letters only.
    Upper,
    Lower,
    /// ASCII white space only.
    Trim,
    StartsWith,
    EndsWith,
    Compare,
    /// Two outputs: the number, and whether the text was one.
    ParseInt,
    ParseFloat,
    /// `{0}`, `{1}`, ... in the first operand replaced by the rest.
    Format,
    /// Phase 37g, maps and sets (the `collections` modules): sorted arrays of entries.
    MapAdd,
    MapRemove,
    /// Two outputs: the value (the type's zero when absent) and whether it was there.
    MapFind,
    MapContains,
    MapLength,
    MapKeys,
    MapValues,
    MapClear,
    SetAdd,
    SetRemove,
    SetContains,
    SetLength,
    SetToArray,
    SetClear,
    SetUnion,
    SetIntersection,
    SetDifference,
}

impl MathFn {
    /// Whether this draws from a stream: two outputs, the value and the stream's next state.
    pub fn is_random(self) -> bool {
        matches!(
            self,
            Self::RandomInt
                | Self::RandomFloat
                | Self::RandomBool
                | Self::RandomUnitVector
                | Self::RandomPointInBox
        )
    }
}

/// A math operation on values of type `ty` (the first operand's type).
#[derive(Debug, Clone, PartialEq)]
pub struct MathOp {
    pub func: MathFn,
    pub ty: TypeDesc,
}

const INTS: [TypeDesc; 4] = [TypeDesc::I32, TypeDesc::I64, TypeDesc::U32, TypeDesc::U64];
const FLOATS: [TypeDesc; 2] = [TypeDesc::F32, TypeDesc::F64];
const VECTORS: [TypeDesc; 3] = [TypeDesc::Vec2, TypeDesc::Vec3, TypeDesc::Vec4];

fn name(ty: &TypeDesc) -> &'static str {
    ty.kind().name()
}

struct Gen {
    out: Vec<NodeDef>,
}

impl Gen {
    fn node(
        &mut self,
        key: String,
        title: &str,
        category: &str,
        pins: Vec<PinDef>,
        func: MathFn,
        ty: &TypeDesc,
    ) {
        self.out.push(NodeDef {
            key,
            title: title.to_owned(),
            category: category.to_owned(),
            tooltip: None,
            kind: NodeKind::Pure,
            pins,
            op: NodeOp::Math(MathOp {
                func,
                ty: ty.clone(),
            }),
        });
    }

    /// `math.<Op>.<type>`: inputs of `ty` named `ins`, one output `Result` of `result`.
    fn math(&mut self, func: MathFn, ty: &TypeDesc, ins: &[&str], result: TypeDesc) {
        let pins = ins
            .iter()
            .map(|n| input(n, ty.clone()))
            .chain([PinDef::output("Result", result)])
            .collect();
        let op = format!("{func:?}");
        self.node(
            format!("math.{op}.{}", name(ty)),
            &op,
            &format!("Math|{}", name(ty)),
            pins,
            func,
            ty,
        );
    }

    fn custom(
        &mut self,
        key: &str,
        func: MathFn,
        ty: &TypeDesc,
        category: &str,
        pins: Vec<PinDef>,
    ) {
        let title = format!("{func:?}");
        self.node(key.to_owned(), &title, category, pins, func, ty);
    }
}

/// An input pin starting at the type's zero value.
fn input(name: &str, ty: TypeDesc) -> PinDef {
    let default = PropertyValue::default_for(&ty);
    PinDef::input(name, ty).with_default(default)
}

fn components(ty: &TypeDesc) -> &'static [&'static str] {
    match ty {
        TypeDesc::Vec2 => &["X", "Y"],
        TypeDesc::Vec3 => &["X", "Y", "Z"],
        TypeDesc::Color => &["R", "G", "B", "A"],
        _ => &["X", "Y", "Z", "W"],
    }
}

pub(super) fn generated() -> Vec<NodeDef> {
    use MathFn::*;
    let mut g = Gen { out: Vec::new() };
    let comparisons = [Equal, NotEqual, Less, LessEqual, Greater, GreaterEqual];

    for ty in INTS.iter().chain(&FLOATS) {
        for func in [Add, Subtract, Multiply, Divide, Modulo, Min, Max] {
            g.math(func, ty, &["A", "B"], ty.clone());
        }
        for func in comparisons {
            g.math(func, ty, &["A", "B"], TypeDesc::Bool);
        }
        g.math(Clamp, ty, &["Value", "Min", "Max"], ty.clone());
        if !matches!(ty, TypeDesc::U32 | TypeDesc::U64) {
            g.math(Abs, ty, &["Value"], ty.clone());
            g.math(Negate, ty, &["Value"], ty.clone());
        }
    }
    for ty in &FLOATS {
        for func in [
            Sin, Cos, Tan, Asin, Acos, Atan, Sqrt, Exp, Ln, Floor, Ceil, Round, ToRadians,
            ToDegrees,
        ] {
            g.math(func, ty, &["Value"], ty.clone());
        }
        g.math(Atan2, ty, &["Y", "X"], ty.clone());
        g.math(Pow, ty, &["Base", "Exponent"], ty.clone());
        g.math(Lerp, ty, &["A", "B", "Alpha"], ty.clone());
    }

    let alpha = || input("Alpha", TypeDesc::F32);
    for ty in VECTORS.iter().chain([&TypeDesc::Color]) {
        let n = name(ty);
        let category = format!("Math|{n}");
        let is_color = matches!(ty, TypeDesc::Color);
        let binary: &[MathFn] = if is_color {
            &[Add, Multiply]
        } else {
            &[Add, Subtract, Multiply, Divide, Min, Max]
        };
        for &func in binary {
            g.math(func, ty, &["A", "B"], ty.clone());
        }
        for func in [Equal, NotEqual] {
            g.math(func, ty, &["A", "B"], TypeDesc::Bool);
        }
        g.custom(
            &format!("math.Scale.{n}"),
            Scale,
            ty,
            &category,
            vec![
                input("Value", ty.clone()),
                PinDef::input("Scale", TypeDesc::F32).with_default(PropertyValue::F32(1.0)),
                PinDef::output("Result", ty.clone()),
            ],
        );
        g.custom(
            &format!("math.Lerp.{n}"),
            Lerp,
            ty,
            &category,
            vec![
                input("A", ty.clone()),
                input("B", ty.clone()),
                alpha(),
                PinDef::output("Result", ty.clone()),
            ],
        );
        let parts = components(ty);
        let mut make: Vec<PinDef> = parts.iter().map(|p| input(p, TypeDesc::F32)).collect();
        make.push(PinDef::output("Result", ty.clone()));
        g.custom(&format!("math.Make.{n}"), Make, ty, &category, make);
        let mut split = vec![input("Value", ty.clone())];
        split.extend(parts.iter().map(|p| PinDef::output(p, TypeDesc::F32)));
        g.custom(&format!("math.Break.{n}"), Break, ty, &category, split);
        if is_color {
            continue;
        }
        g.math(Negate, ty, &["Value"], ty.clone());
        g.math(Normalize, ty, &["Value"], ty.clone());
        g.math(Dot, ty, &["A", "B"], TypeDesc::F32);
        g.math(Distance, ty, &["A", "B"], TypeDesc::F32);
        g.math(Length, ty, &["Value"], TypeDesc::F32);
        g.math(LengthSquared, ty, &["Value"], TypeDesc::F32);
        if matches!(ty, TypeDesc::Vec3) {
            g.math(Cross, ty, &["A", "B"], ty.clone());
        }
    }

    g.custom(
        "math.Ease",
        Ease,
        &TypeDesc::F32,
        "Math|f32",
        vec![
            input("Alpha", TypeDesc::F32),
            super::ease_pin(),
            PinDef::output("Result", TypeDesc::F32),
        ],
    );

    let quat = TypeDesc::Quat;
    let quat_category = "Math|quat";
    g.math(Multiply, &quat, &["A", "B"], quat.clone());
    g.math(Inverse, &quat, &["Value"], quat.clone());
    g.math(Normalize, &quat, &["Value"], quat.clone());
    g.math(Identity, &quat, &[], quat.clone());
    for func in [Equal, NotEqual] {
        g.math(func, &quat, &["A", "B"], TypeDesc::Bool);
    }
    g.custom(
        "math.Slerp.quat",
        Slerp,
        &quat,
        quat_category,
        vec![
            input("A", quat.clone()),
            input("B", quat.clone()),
            alpha(),
            PinDef::output("Result", quat.clone()),
        ],
    );
    g.custom(
        "math.Rotate.quat",
        Rotate,
        &quat,
        quat_category,
        vec![
            input("Rotation", quat.clone()),
            input("Vector", TypeDesc::Vec3),
            PinDef::output("Result", TypeDesc::Vec3),
        ],
    );
    g.custom(
        "math.FromAxisAngle.quat",
        FromAxisAngle,
        &quat,
        quat_category,
        vec![
            PinDef::input("Axis", TypeDesc::Vec3)
                .with_default(PropertyValue::Vec3([0.0, 1.0, 0.0])),
            input("Angle", TypeDesc::F32),
            PinDef::output("Result", quat.clone()),
        ],
    );
    for func in [RotationX, RotationY, RotationZ] {
        g.custom(
            &format!("math.{func:?}.quat"),
            func,
            &quat,
            quat_category,
            vec![
                input("Angle", TypeDesc::F32),
                PinDef::output("Result", quat.clone()),
            ],
        );
    }
    g.custom(
        "math.LookAt.quat",
        LookAt,
        &quat,
        quat_category,
        vec![
            input("Eye", TypeDesc::Vec3),
            input("Target", TypeDesc::Vec3),
            PinDef::input("Up", TypeDesc::Vec3).with_default(PropertyValue::Vec3([0.0, 1.0, 0.0])),
            PinDef::output("Result", quat.clone()),
        ],
    );
    let parts = ["X", "Y", "Z", "W"];
    let mut make: Vec<PinDef> = parts.iter().map(|p| input(p, TypeDesc::F32)).collect();
    make.push(PinDef::output("Result", quat.clone()));
    g.custom("math.Make.quat", Make, &quat, quat_category, make);
    let mut split = vec![input("Value", quat.clone())];
    split.extend(parts.iter().map(|p| PinDef::output(p, TypeDesc::F32)));
    g.custom("math.Break.quat", Break, &quat, quat_category, split);

    let mat = TypeDesc::Mat4;
    let mat_category = "Math|mat4";
    g.math(Multiply, &mat, &["A", "B"], mat.clone());
    g.math(Inverse, &mat, &["Value"], mat.clone());
    g.math(Identity, &mat, &[], mat.clone());
    for func in [Equal, NotEqual] {
        g.math(func, &mat, &["A", "B"], TypeDesc::Bool);
    }
    for (func, pin) in [(TransformPoint, "Point"), (TransformVector, "Vector")] {
        g.custom(
            &format!("math.{func:?}.mat4"),
            func,
            &mat,
            mat_category,
            vec![
                input("Matrix", mat.clone()),
                input(pin, TypeDesc::Vec3),
                PinDef::output("Result", TypeDesc::Vec3),
            ],
        );
    }
    g.custom(
        "math.Compose.mat4",
        Compose,
        &mat,
        mat_category,
        vec![
            input("Translation", TypeDesc::Vec3),
            input("Rotation", TypeDesc::Quat),
            PinDef::input("Scale", TypeDesc::Vec3).with_default(PropertyValue::Vec3([1.0; 3])),
            PinDef::output("Result", mat.clone()),
        ],
    );

    let boolean = TypeDesc::Bool;
    for func in [And, Or, Xor] {
        g.custom(
            &format!("logic.{func:?}"),
            func,
            &boolean,
            "Math|bool",
            vec![
                input("A", boolean.clone()),
                input("B", boolean.clone()),
                PinDef::output("Result", boolean.clone()),
            ],
        );
    }
    g.custom(
        "logic.Not",
        Not,
        &boolean,
        "Math|bool",
        vec![
            input("Value", boolean.clone()),
            PinDef::output("Result", boolean.clone()),
        ],
    );
    for ty in [
        TypeDesc::Bool,
        TypeDesc::String,
        TypeDesc::Entity,
        TypeDesc::Asset,
    ] {
        for func in [Equal, NotEqual] {
            g.math(func, &ty, &["A", "B"], TypeDesc::Bool);
        }
    }
    let enum_pin = || {
        PinKind::Wildcard(Wildcard {
            group: 0,
            array: false,
            accepts: Accepts::Enum,
            part: super::Part::Whole,
        })
    };
    for func in [Equal, NotEqual] {
        g.custom(
            &format!("math.{func:?}.enum"),
            func,
            &TypeDesc::I32,
            "Math|enum",
            vec![
                PinDef::new("A", PinDir::In, enum_pin()),
                PinDef::new("B", PinDir::In, enum_pin()),
                PinDef::output("Result", TypeDesc::Bool),
            ],
        );
    }

    let string = TypeDesc::String;
    g.custom(
        "string.Append",
        Append,
        &string,
        "Math|string",
        vec![
            input("A", string.clone()),
            input("B", string.clone()),
            PinDef::output("Result", string.clone()),
        ],
    );
    g.custom(
        "string.Length",
        StringLength,
        &string,
        "Math|string",
        vec![
            input("Value", string.clone()),
            PinDef::output("Result", TypeDesc::I32),
        ],
    );
    g.custom(
        "string.Contains",
        Contains,
        &string,
        "Math|string",
        vec![
            input("Text", string.clone()),
            input("Part", string.clone()),
            PinDef::output("Result", TypeDesc::Bool),
        ],
    );
    for ty in INTS.iter().chain(&FLOATS).chain(&VECTORS).chain(&[
        TypeDesc::Color,
        TypeDesc::Quat,
        TypeDesc::Bool,
        TypeDesc::Entity,
        TypeDesc::Asset,
    ]) {
        g.custom(
            &format!("string.From.{}", name(ty)),
            ToString,
            ty,
            "Math|string",
            vec![
                input("Value", ty.clone()),
                PinDef::output("Result", string.clone()),
            ],
        );
    }
    g.custom(
        "entity.IsValid",
        IsValid,
        &TypeDesc::Entity,
        "Math|entity",
        vec![
            input("Value", TypeDesc::Entity),
            PinDef::output("Result", TypeDesc::Bool),
        ],
    );

    gameplay_maths(&mut g);
    text_helpers(&mut g);

    // A branch condition as a `Select` index or a count: false is 0, true is 1.
    g.out.push(NodeDef {
        key: "convert.bool.i32".to_owned(),
        title: "To i32".to_owned(),
        category: "Math|Conversions".to_owned(),
        tooltip: None,
        kind: NodeKind::Pure,
        pins: vec![
            input("Value", TypeDesc::Bool),
            PinDef::output("Result", TypeDesc::I32),
        ],
        op: NodeOp::Convert {
            from: TypeDesc::Bool,
            to: TypeDesc::I32,
        },
    });
    for from in INTS.iter().chain(&FLOATS) {
        for to in INTS.iter().chain(&FLOATS) {
            if from == to {
                continue;
            }
            g.out.push(NodeDef {
                key: format!("convert.{}.{}", name(from), name(to)),
                title: format!("To {}", name(to)),
                category: "Math|Conversions".to_owned(),
                tooltip: None,
                kind: NodeKind::Pure,
                pins: vec![
                    input("Value", from.clone()),
                    PinDef::output("Result", to.clone()),
                ],
                op: NodeOp::Convert {
                    from: from.clone(),
                    to: to.clone(),
                },
            });
        }
    }
    g.out
}

fn with_default(name: &str, ty: TypeDesc, value: PropertyValue) -> PinDef {
    PinDef::input(name, ty).with_default(value)
}

/// Phase 37c's nodes: what `ackee_core::mathf` computes, and bitwise integer operations.
fn gameplay_maths(g: &mut Gen) {
    use MathFn::*;
    let f32_ty = TypeDesc::F32;
    let vec3 = TypeDesc::Vec3;
    let quat = TypeDesc::Quat;
    let float = |name: &str| input(name, TypeDesc::F32);
    let result = |ty: &TypeDesc| PinDef::output("Result", ty.clone());
    let category = |ty: &TypeDesc| format!("Math|{}", name(ty));

    g.math(Sign, &f32_ty, &["Value"], f32_ty.clone());
    g.math(Sign, &TypeDesc::I32, &["Value"], TypeDesc::I32);
    g.math(Frac, &f32_ty, &["Value"], f32_ty.clone());
    g.custom(
        "math.Wrap.f32",
        Wrap,
        &f32_ty,
        &category(&f32_ty),
        vec![
            float("Value"),
            float("Min"),
            with_default("Max", TypeDesc::F32, PropertyValue::F32(1.0)),
            result(&f32_ty),
        ],
    );
    for func in [MapRange, MapRangeClamped] {
        g.custom(
            &format!("math.{func:?}.f32"),
            func,
            &f32_ty,
            &category(&f32_ty),
            vec![
                float("Value"),
                float("InA"),
                with_default("InB", TypeDesc::F32, PropertyValue::F32(1.0)),
                float("OutA"),
                with_default("OutB", TypeDesc::F32, PropertyValue::F32(1.0)),
                result(&f32_ty),
            ],
        );
    }
    g.custom(
        "math.InRange.f32",
        InRange,
        &f32_ty,
        &category(&f32_ty),
        vec![
            float("Value"),
            float("Min"),
            with_default("Max", TypeDesc::F32, PropertyValue::F32(1.0)),
            with_default("InclusiveMin", TypeDesc::Bool, PropertyValue::Bool(true)),
            with_default("InclusiveMax", TypeDesc::Bool, PropertyValue::Bool(true)),
            result(&TypeDesc::Bool),
        ],
    );
    g.custom(
        "math.NearlyEqual.f32",
        NearlyEqual,
        &f32_ty,
        &category(&f32_ty),
        vec![
            float("A"),
            float("B"),
            with_default("Tolerance", TypeDesc::F32, PropertyValue::F32(1.0e-4)),
            result(&TypeDesc::Bool),
        ],
    );
    g.custom(
        "math.SmoothStep.f32",
        SmoothStep,
        &f32_ty,
        &category(&f32_ty),
        vec![
            float("Edge0"),
            with_default("Edge1", TypeDesc::F32, PropertyValue::F32(1.0)),
            float("Value"),
            result(&f32_ty),
        ],
    );
    g.math(Step, &f32_ty, &["Edge", "Value"], f32_ty.clone());
    g.custom(
        "math.Log.f32",
        Log,
        &f32_ty,
        &category(&f32_ty),
        vec![
            with_default("Value", TypeDesc::F32, PropertyValue::F32(1.0)),
            with_default("Base", TypeDesc::F32, PropertyValue::F32(10.0)),
            result(&f32_ty),
        ],
    );
    g.custom(
        "math.Log2.f32",
        Log2,
        &f32_ty,
        &category(&f32_ty),
        vec![
            with_default("Value", TypeDesc::F32, PropertyValue::F32(1.0)),
            result(&f32_ty),
        ],
    );

    for ty in &INTS {
        for func in [BitAnd, BitOr, BitXor] {
            g.math(func, ty, &["A", "B"], ty.clone());
        }
        g.math(BitNot, ty, &["Value"], ty.clone());
        for func in [ShiftLeft, ShiftRight] {
            g.custom(
                &format!("math.{func:?}.{}", name(ty)),
                func,
                ty,
                &category(ty),
                vec![
                    input("Value", ty.clone()),
                    input("Shift", TypeDesc::I32),
                    result(ty),
                ],
            );
        }
    }

    for ty in [
        TypeDesc::F32,
        TypeDesc::Vec2,
        TypeDesc::Vec3,
        TypeDesc::Quat,
    ] {
        g.custom(
            &format!("math.InterpTo.{}", name(&ty)),
            InterpTo,
            &ty,
            &category(&ty),
            vec![
                input("Current", ty.clone()),
                input("Target", ty.clone()),
                float("DeltaTime"),
                with_default("Speed", TypeDesc::F32, PropertyValue::F32(1.0)),
                result(&ty),
            ],
        );
    }

    let up = || PropertyValue::Vec3([0.0, 1.0, 0.0]);
    g.custom(
        "math.Reflect.vec3",
        Reflect,
        &vec3,
        &category(&vec3),
        vec![
            input("Value", vec3.clone()),
            with_default("Normal", vec3.clone(), up()),
            result(&vec3),
        ],
    );
    g.custom(
        "math.Project.vec3",
        Project,
        &vec3,
        &category(&vec3),
        vec![
            input("Value", vec3.clone()),
            with_default("Onto", vec3.clone(), up()),
            result(&vec3),
        ],
    );
    g.custom(
        "math.ProjectOnPlane.vec3",
        ProjectOnPlane,
        &vec3,
        &category(&vec3),
        vec![
            input("Value", vec3.clone()),
            with_default("Normal", vec3.clone(), up()),
            result(&vec3),
        ],
    );
    g.math(Angle, &vec3, &["A", "B"], TypeDesc::F32);
    for ty in [TypeDesc::Vec2, TypeDesc::Vec3] {
        g.custom(
            &format!("math.ClampLength.{}", name(&ty)),
            ClampLength,
            &ty,
            &category(&ty),
            vec![
                input("Value", ty.clone()),
                with_default("Max", TypeDesc::F32, PropertyValue::F32(1.0)),
                result(&ty),
            ],
        );
    }
    g.custom(
        "math.RotateAround.vec3",
        RotateAround,
        &vec3,
        &category(&vec3),
        vec![
            input("Point", vec3.clone()),
            input("Pivot", vec3.clone()),
            with_default("Axis", vec3.clone(), up()),
            float("Angle"),
            result(&vec3),
        ],
    );

    g.custom(
        "math.FromEuler.quat",
        FromEuler,
        &quat,
        &category(&quat),
        vec![input("Euler", vec3.clone()), result(&quat)],
    );
    for func in [ToEuler, Forward, Right, Up] {
        g.custom(
            &format!("math.{func:?}.quat"),
            func,
            &quat,
            &category(&quat),
            vec![input("Value", quat.clone()), result(&vec3)],
        );
    }
    g.custom(
        "math.FindLookAt.quat",
        FindLookAt,
        &quat,
        &category(&quat),
        vec![
            input("From", vec3.clone()),
            with_default("To", vec3.clone(), PropertyValue::Vec3([0.0, 0.0, -1.0])),
            result(&quat),
        ],
    );
}

/// `random.<Op>`: a draw from the graph's own stream, the `u64` variable its `stream` setting
/// names, which the node advances. A graph's draws never shift another graph's or the game's
/// (`native.random`), and the same seed gives the same draws as `ackee::mathf::Stream` in
/// either SDK.
pub(super) fn random_node(
    rest: &str,
    settings: &std::collections::BTreeMap<String, super::PropertyLiteral>,
    ctx: &super::GraphContext<'_>,
) -> Result<NodeDef, super::ResolveError> {
    use MathFn::*;
    let (func, ty, mut pins) = match rest {
        "Int" => (
            RandomInt,
            TypeDesc::I32,
            vec![
                input("Min", TypeDesc::I32),
                with_default("Max", TypeDesc::I32, PropertyValue::I32(100)),
            ],
        ),
        "Float" => (
            RandomFloat,
            TypeDesc::F32,
            vec![
                input("Min", TypeDesc::F32),
                with_default("Max", TypeDesc::F32, PropertyValue::F32(1.0)),
            ],
        ),
        "Bool" => (RandomBool, TypeDesc::Bool, Vec::new()),
        "UnitVector" => (RandomUnitVector, TypeDesc::Vec3, Vec::new()),
        "PointInBox" => (
            RandomPointInBox,
            TypeDesc::Vec3,
            vec![
                with_default("Min", TypeDesc::Vec3, PropertyValue::Vec3([-1.0; 3])),
                with_default("Max", TypeDesc::Vec3, PropertyValue::Vec3([1.0; 3])),
            ],
        ),
        _ => return Err(super::ResolveError::Unknown),
    };
    let stream = match settings.get("stream") {
        Some(super::PropertyLiteral::Text(stream)) => stream.clone(),
        _ => {
            return Err(super::invalid(
                "`stream` names the graph's `u64` variable the node draws from",
            ));
        }
    };
    let variable = ctx
        .asset
        .variable(&stream)
        .ok_or_else(|| super::invalid(format!("the graph has no variable `{stream}`")))?;
    if variable.ty != crate::types::TypeExpr::Simple(ackee_reflect::PropertyType::U64) {
        return Err(super::invalid(format!(
            "the stream `{stream}` is a `{}`, not a `u64`",
            variable.ty
        )));
    }
    let mut all = vec![PinDef::exec_in("exec"), PinDef::exec_out("then")];
    all.append(&mut pins);
    all.push(PinDef::output("Result", ty.clone()));
    Ok(NodeDef {
        key: format!("random.{rest}"),
        title: format!("Random {rest}"),
        category: "Math|Random".to_owned(),
        tooltip: None,
        kind: NodeKind::Impure,
        pins: all,
        op: NodeOp::Random { func, stream },
    })
}

/// Phase 37d's nodes: what `ackee_core::strings` computes.
fn text_helpers(g: &mut Gen) {
    use MathFn::*;
    let string = TypeDesc::String;
    let text = |name: &str| input(name, TypeDesc::String);
    let result = |ty: TypeDesc| PinDef::output("Result", ty);
    let category = "Math|string";
    let mut add = |func: MathFn, pins: Vec<PinDef>| {
        g.custom(&format!("string.{func:?}"), func, &string, category, pins);
    };
    add(
        Substring,
        vec![
            text("Text"),
            input("Start", TypeDesc::I32),
            with_default("Length", TypeDesc::I32, PropertyValue::I32(1)),
            result(string.clone()),
        ],
    );
    add(
        Split,
        vec![
            text("Text"),
            with_default(
                "Separator",
                string.clone(),
                PropertyValue::String(",".into()),
            ),
            result(TypeDesc::Array(Box::new(string.clone()))),
        ],
    );
    add(
        Join,
        vec![
            input("Pieces", TypeDesc::Array(Box::new(string.clone()))),
            with_default(
                "Separator",
                string.clone(),
                PropertyValue::String(", ".into()),
            ),
            result(string.clone()),
        ],
    );
    add(
        Replace,
        vec![
            text("Text"),
            text("From"),
            text("To"),
            result(string.clone()),
        ],
    );
    add(
        Find,
        vec![text("Text"), text("Part"), result(TypeDesc::I32)],
    );
    for func in [Upper, Lower, Trim] {
        add(func, vec![text("Text"), result(string.clone())]);
    }
    for func in [StartsWith, EndsWith] {
        add(
            func,
            vec![text("Text"), text("Part"), result(TypeDesc::Bool)],
        );
    }
    add(Compare, vec![text("A"), text("B"), result(TypeDesc::I32)]);
    for (func, ty) in [(ParseInt, TypeDesc::I32), (ParseFloat, TypeDesc::F32)] {
        add(
            func,
            vec![
                text("Text"),
                result(ty),
                PinDef::output("Success", TypeDesc::Bool),
            ],
        );
    }
}

/// The most arguments a `string.Format` node takes.
pub const MAX_FORMAT_ARGS: usize = 16;

/// `string.Format`: the format and `args` texts (2 by default) to put in its `{0}`, `{1}`, ...
pub(super) fn format_node(
    settings: &std::collections::BTreeMap<String, super::PropertyLiteral>,
) -> Result<NodeDef, super::ResolveError> {
    let args = super::builtins::count_setting(settings, "args", 2, 1)?.min(MAX_FORMAT_ARGS);
    let mut pins = vec![input("Format", TypeDesc::String)];
    pins.extend((0..args).map(|i| input(&format!("Arg{i}"), TypeDesc::String)));
    pins.push(PinDef::output("Result", TypeDesc::String));
    Ok(NodeDef {
        key: "string.Format".to_owned(),
        title: "Format Text".to_owned(),
        category: "Math|string".to_owned(),
        tooltip: None,
        kind: NodeKind::Pure,
        pins,
        op: NodeOp::Math(MathOp {
            func: MathFn::Format,
            ty: TypeDesc::String,
        }),
    })
}
