//! [`abi_table!`]: the one table the host's ABI shims are generated from.

/// Generates a scripting ABI's host shims, its function table and the list of its calls from
/// one table, one row per call.
///
/// ```text
/// abi_table! {
///     /// The host's function table.
///     pub(crate) static HOST_API: AckeeApi {
///         abi_major: ACKEE_API_VERSION_MAJOR,
///         abi_minor: ACKEE_API_VERSION_MINOR,
///         struct_size: size_of::<AckeeApi>() as u32,
///     }
///     modes: modes;
///
///     find_entity(name: Str) -> AckeeEntity = AckeeEntity::default(); host => api_gameplay::find_entity;
///     entity_name(entity: AckeeEntity, out: TextOut) -> usize = 0; host => api_gameplay::entity_name;
///     get_transform(entity: AckeeEntity, out: Out<AckeeTransform>) -> AckeeStatus = ACKEE_ERROR;
///         own(entity) => api::get_transform;
///     log(); manual => api::host_log;
/// }
/// ```
///
/// A row is `name(parameters) -> return = default; mode => engine_function;`:
/// - **name**: the C name, which is also the function table's field;
/// - **parameters**: each `name: Kind`, where the kind (see the crate's table) says which C
///   parameters it stands for and what the engine function receives. The host pointer is
///   implied: every call takes one first;
/// - **return** and **default**: the C return type, and what the call returns when an argument
///   is refused, the host is missing, the call is refused in a parallel tick or the engine
///   function panics. Both are left out for a call returning nothing;
/// - **mode**: how the call reaches the host, as a function of the `modes` module named at the
///   top: `host`, `parallel`, any other the module defines, `own(entity_param)` (the host's
///   `own` is given that entity parameter), `free` (no host; the engine function gets only the
///   arguments, under [`guard`](crate::guard)) or `manual` (a hand-written shim at the path:
///   nothing is generated, and the row's parameters are not read);
/// - **engine function**: a safe Rust function taking the mode's state (for `host`-like modes,
///   whatever the mode's closure is given) and then the decoded arguments in order.
///
/// The arguments are decoded in order before the host is reached, so a refused argument
/// returns the default without touching the host. The macro writes the shims, a `static` of the
/// table type with the header's fields and one field per row, and `ABI_CALLS`, the rows' names
/// in order. The rows' order is the table type's field order by convention (fields are named,
/// so the compiler does not hold the table to it; the host's tests do).
#[macro_export]
macro_rules! abi_table {
    (
        $(#[$static_attr:meta])*
        $vis:vis static $api_static:ident : $api:ident {
            $($header:ident : $header_value:expr),* $(,)?
        }
        modes: $modes:ident;
        $(
            $(#[$attr:meta])*
            $name:ident ( $($params:tt)* ) $(-> $ret:ty)? $(= $default:expr)? ;
                $mode:ident $(($own:ident))? => $path:path ;
        )*
    ) => {
        $(
            $crate::__abi_shim! {
                [$(#[$attr])*] [$name] [$($ret)?] [$($default)?] [$mode] [$($own)?] [$path] [$modes]
                $($params)*
            }
        )*

        $(#[$static_attr])*
        $vis static $api_static: $api = $api {
            $($header: $header_value,)*
            $($name: $crate::__abi_field!($mode $name $path),)*
        };

        /// The table's calls, in its order (the header's fields left out).
        $vis const ABI_CALLS: &[&str] = &[$(stringify!($name)),*];
    };
}

/// A row's field in the function table: the generated shim, or a hand-written one.
#[doc(hidden)]
#[macro_export]
macro_rules! __abi_field {
    (manual $name:ident $path:path) => {
        $path
    };
    ($mode:ident $name:ident $path:path) => {
        $name
    };
}

/// One row's shim. The parameters are munched one at a time into three lists: the C
/// parameters, the statements decoding them, and the engine function's arguments. A kind with
/// two C parameters names its second (`length`, `capacity`, `count`) in the macro, so each
/// expansion's name is its own (macro hygiene) and two strings in one call do not clash.
#[doc(hidden)]
#[macro_export]
macro_rules! __abi_shim {
    // A hand-written shim: nothing to generate.
    ([$($attr:tt)*] [$name:ident] [$($ret:ty)?] [$($default:expr)?] [manual] [] [$path:path]
        [$modes:ident] $($params:tt)*) => {};
    // A call returning nothing defaults to `()`.
    ([$($attr:tt)*] [$name:ident] [] [] [$mode:ident] [$($own:ident)?] [$path:path]
        [$modes:ident] $($params:tt)*) => {
        $crate::__abi_shim! {
            @munch [()] [[$($attr)*] [$name] [] [$mode] [$($own)?] [$path] [$modes]] [] [] []
            $($params)*
        }
    };
    ([$($attr:tt)*] [$name:ident] [$ret:ty] [$default:expr] [$mode:ident] [$($own:ident)?]
        [$path:path] [$modes:ident] $($params:tt)*) => {
        $crate::__abi_shim! {
            @munch [$default] [[$($attr)*] [$name] [$ret] [$mode] [$($own)?] [$path] [$modes]]
            [] [] []
            $($params)*
        }
    };
    ([$($attr:tt)*] [$name:ident] [$ret:ty] [] $($rest:tt)*) => {
        ::std::compile_error!(::std::concat!(
            "the ABI row `", ::std::stringify!($name), "` returns a value and needs `= default`"
        ));
    };

    // ----- The kinds ---------------------------------------------------------------------
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : Str $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const ::std::ffi::c_char, length: usize,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `length` readable bytes.
                let ::std::option::Option::Some($p) = (unsafe { $crate::str_in($p, length) }) else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : OptStr $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const ::std::ffi::c_char, length: usize,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `length` readable bytes.
                let $p = unsafe { $crate::str_in($p, length) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : OptBytes $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const ::std::ffi::c_char, length: usize,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `length` readable bytes.
                let $p = unsafe { $crate::bytes_in($p, length) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : LossyStr $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const ::std::ffi::c_char, length: usize,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `length` readable bytes.
                let $p = unsafe { $crate::lossy_in($p, length) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : Bytes $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const ::std::ffi::c_char, length: usize,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `length` readable bytes.
                let ::std::option::Option::Some($p) = (unsafe { $crate::bytes_in($p, length) }) else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : AbiStr $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: $crate::AckeeStr,]
            [$($d)*
                // SAFETY: the ABI's contract: a string's data is null or readable.
                let ::std::option::Option::Some($p) = (unsafe { $crate::abi_str_in($p) }) else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : NonNullAbiStr $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: $crate::AckeeStr,]
            [$($d)*
                // SAFETY: the ABI's contract: a string's data is null or readable.
                let ::std::option::Option::Some($p) =
                    (unsafe { $crate::abi_str_in($p) }).filter(|_| !$p.data.is_null())
                else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : OptAbiStr $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: $crate::AckeeStr,]
            [$($d)*
                // SAFETY: the ABI's contract: a string's data is null or readable.
                let $p = unsafe { $crate::abi_str_in($p) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : In < $t:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or a readable value.
                let ::std::option::Option::Some($p) = (unsafe { $crate::read_in($p) }) else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : OptIn < $t:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or a readable value.
                let $p = unsafe { $crate::read_in($p) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : Out < $t:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *mut $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or a writable value.
                let ::std::option::Option::Some($p) = (unsafe { $crate::Out::new($p) }) else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : OptOut < $t:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *mut $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or a writable value.
                let $p = unsafe { $crate::OptOut::new($p) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : InOut < $t:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *mut $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or a readable and writable value.
                let ::std::option::Option::Some($p) = (unsafe { $crate::InOut::new($p) }) else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : TextOut $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *mut ::std::ffi::c_char, capacity: usize,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `capacity` writable bytes.
                let $p = unsafe { $crate::TextOut::new($p, capacity) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : ArrayIn < $t:ty , $n:literal > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `$n` readable values.
                let ::std::option::Option::Some($p) =
                    (unsafe { $crate::read_in($p.cast::<[$t; $n]>()) })
                else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : ArrayOut < $t:ty , $n:literal > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *mut $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `$n` writable values.
                let ::std::option::Option::Some($p) =
                    (unsafe { $crate::Out::new($p.cast::<[$t; $n]>()) })
                else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : OptArrayOut < $t:ty , $n:literal > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *mut $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `$n` writable values.
                let $p = unsafe { $crate::OptOut::new($p.cast::<[$t; $n]>()) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : TextOut < $n:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *mut ::std::ffi::c_char, capacity: $n,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `capacity` writable bytes.
                let $p = unsafe { $crate::TextOut::new($p, $crate::count(capacity)) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : InText < $t:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or a readable struct whose text is valid.
                let ::std::option::Option::Some($p) = (unsafe { $crate::TextIn::new($p) }) else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : OptInText < $t:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or a readable struct whose text is valid.
                let $p = unsafe { $crate::TextIn::new($p) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : StrSlice < $n:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $crate::AckeeStr, count: $n,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `count` strings whose data is readable.
                let $p = unsafe { $crate::Texts::new($p, $crate::count(count)) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : StrPairs < $n:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $crate::AckeeStr, count: $n,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `count` pairs of strings (twice as many
                // strings) whose data is readable.
                let $p = unsafe {
                    $crate::Texts::new($p, $crate::count(count).saturating_mul(2))
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : InValue $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $crate::AckeeValue,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or a value whose tag names its member.
                let ::std::option::Option::Some($p) = (unsafe { $crate::value_in($p) }) else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : Values < $n:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $crate::AckeeValue, count: $n,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `count` values whose tags name their
                // members.
                let $p = unsafe { $crate::Values::new($p, $crate::count(count)) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : Slice < $t:ty , $n:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $t, count: $n,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `count` readable values.
                let $p = unsafe { $crate::slice_in($p, $crate::count(count)) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : StrictSlice < $t:ty , $n:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $t, count: $n,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `count` readable values.
                let ::std::option::Option::Some($p) =
                    (unsafe { $crate::strict_slice_in($p, $crate::count(count)) })
                else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : SlicePair < $t:ty , $u:ty , $n:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $t, second: *const $u, count: $n,]
            [$($d)*
                // SAFETY: the ABI's contract: each null, or `count` readable values.
                let $p = unsafe {
                    let count = $crate::count(count);
                    ($crate::slice_in($p, count), $crate::slice_in(second, count))
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : SliceOut < $t:ty , $n:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *mut $t, capacity: $n,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or `capacity` writable values.
                let $p = unsafe { $crate::SliceOut::new($p, $crate::count(capacity)) };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : SizedIn < $t:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *const $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or readable for its `struct_size`.
                let ::std::option::Option::Some($p) = (unsafe { $crate::sized_in($p) }) else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : SizedOut < $t:ty > $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed
            [$($c)* $p: *mut $t,]
            [$($d)*
                // SAFETY: the ABI's contract: null, or writable for its `struct_size`.
                let ::std::option::Option::Some($p) = (unsafe { $crate::SizedOut::new($p) }) else {
                    return $default;
                };
            ]
            [$($a)* $p,]
            $($($rest)*)?
        }
    };
    // A plain value, passed as it is.
    (@munch [$default:expr] $fixed:tt [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]
        $p:ident : $t:ty $(, $($rest:tt)*)?) => {
        $crate::__abi_shim! {
            @munch [$default] $fixed [$($c)* $p: $t,] [$($d)*] [$($a)* $p,] $($($rest)*)?
        }
    };

    // ----- The shim ----------------------------------------------------------------------
    // No host: the engine function gets the arguments alone, under a panic guard.
    (@munch [$default:expr]
        [[$($attr:tt)*] [$name:ident] [$($ret:ty)?] [free] [] [$path:path] [$modes:ident]]
        [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]) => {
        $($attr)*
        unsafe extern "C" fn $name(_host: *mut ::std::ffi::c_void, $($c)*) $(-> $ret)? {
            $($d)*
            $crate::guard($default, move || $path($($a)*))
        }
    };
    // A call on one entity: the host's `own` mode is given it.
    (@munch [$default:expr]
        [[$($attr:tt)*] [$name:ident] [$($ret:ty)?] [own] [$own:ident] [$path:path]
            [$modes:ident]]
        [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]) => {
        $($attr)*
        unsafe extern "C" fn $name(host: *mut ::std::ffi::c_void, $($c)*) $(-> $ret)? {
            $($d)*
            $modes::own(host, $own, $default, move |state, world| {
                $path(state, world, $($a)*)
            })
        }
    };
    // Any other mode is a function of the modes module.
    (@munch [$default:expr]
        [[$($attr:tt)*] [$name:ident] [$($ret:ty)?] [$mode:ident] [] [$path:path] [$modes:ident]]
        [$($c:tt)*] [$($d:tt)*] [$($a:tt)*]) => {
        $($attr)*
        unsafe extern "C" fn $name(host: *mut ::std::ffi::c_void, $($c)*) $(-> $ret)? {
            $($d)*
            $modes::$mode(host, $default, move |state, world| $path(state, world, $($a)*))
        }
    };
}
