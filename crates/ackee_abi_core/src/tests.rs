//! The core's edge cases. These run under Miri in CI (`scripts/ci-local.sh`'s `miri` step), so
//! every pointer the tests hand the decoders is a real one with real provenance.

use std::ffi::c_char;
use std::mem::size_of;
use std::ptr;

use super::*;
use ackee_script_api::*;

fn chars(text: &[u8]) -> *const c_char {
    text.as_ptr().cast()
}

// ----- Text in ------------------------------------------------------------------------------

#[test]
fn text_in_reads_utf8_and_refuses_what_is_not_text() {
    // SAFETY: the pointers are null or point at the arrays beside them.
    unsafe {
        assert_eq!(str_in(chars(b"crate"), 5), Some("crate"));
        assert_eq!(
            str_in(chars(b"crate"), 3),
            Some("cra"),
            "a length, not a terminator"
        );
        assert_eq!(str_in(chars("né".as_bytes()), 3), Some("né"));
        // Null is the empty string when the length is 0, and refused otherwise.
        assert_eq!(str_in(ptr::null(), 0), Some(""));
        assert_eq!(str_in(ptr::null(), 4), None);
        // A zero length with a real pointer is the empty string.
        assert_eq!(str_in(chars(b"x"), 0), Some(""));
        // Bad UTF-8: a lone continuation byte, a truncated sequence, an overlong encoding.
        assert_eq!(str_in(chars(&[0x80]), 1), None);
        assert_eq!(
            str_in(chars("né".as_bytes()), 2),
            None,
            "cut inside a character"
        );
        assert_eq!(str_in(chars(&[0xc0, 0xaf]), 2), None);
        // Interior NULs are text like any other byte.
        assert_eq!(str_in(chars(b"a\0b"), 3), Some("a\0b"));
        // A length no allocation can have is refused before it reaches `from_raw_parts`.
        assert_eq!(str_in(chars(b"x"), usize::MAX), None);
    }
}

#[test]
fn bytes_in_takes_anything_but_null_with_a_length() {
    // SAFETY: as above.
    unsafe {
        assert_eq!(bytes_in(chars(&[0xff, 0x00]), 2), Some(&[0xff, 0x00][..]));
        assert_eq!(bytes_in(ptr::null(), 0), Some(&[][..]));
        assert_eq!(bytes_in(ptr::null(), 1), None);
    }
}

#[test]
fn an_abi_str_decodes_as_text_does() {
    let text = AckeeStr {
        data: chars(b"lever"),
        length: 5,
    };
    let null = AckeeStr {
        data: ptr::null(),
        length: 0,
    };
    let bad = AckeeStr {
        data: ptr::null(),
        length: 2,
    };
    // SAFETY: as above.
    unsafe {
        assert_eq!(abi_str_in(text), Some("lever"));
        assert_eq!(abi_str_in(null), Some(""));
        assert_eq!(abi_str_in(bad), None);
    }
}

// ----- Values in ----------------------------------------------------------------------------

#[test]
fn a_value_in_is_copied_and_null_is_refused() {
    let value = [1.0f32, 2.0, 3.0];
    // SAFETY: null, or a readable array.
    unsafe {
        assert_eq!(read_in(&value), Some([1.0, 2.0, 3.0]));
        assert_eq!(read_in(ptr::null::<[f32; 3]>()), None);
    }
}

#[test]
fn a_misaligned_pointer_is_treated_as_null() {
    let words = [0u32; 4];
    let misaligned = words.as_ptr().cast::<u8>().wrapping_add(1).cast::<u32>();
    let mut out = [0u32; 4];
    let misaligned_out = out.as_mut_ptr().cast::<u8>().wrapping_add(1).cast::<u32>();
    // SAFETY: the decoders refuse the pointers before reading or writing through them.
    unsafe {
        assert_eq!(read_in(misaligned), None);
        assert!(Out::new(misaligned_out).is_none());
        assert!(!OptOut::new(misaligned_out).is_some());
        assert!(slice_in(misaligned, 2).is_empty());
        assert!(SliceOut::new(misaligned_out, 2).is_empty());
    }
    assert_eq!(out, [0; 4], "nothing was written");
}

#[test]
fn a_slice_in_is_empty_for_null_or_zero() {
    let values = [4u32, 5, 6];
    // SAFETY: null, or `values` with a count within it.
    unsafe {
        assert_eq!(slice_in(values.as_ptr(), 3), &[4, 5, 6]);
        assert_eq!(slice_in(values.as_ptr(), 2), &[4, 5]);
        assert!(slice_in(values.as_ptr(), 0).is_empty());
        assert!(slice_in(ptr::null::<u32>(), 3).is_empty());
    }
}

#[test]
fn a_count_that_does_not_fit_is_zero() {
    assert_eq!(count(7u32), 7);
    assert_eq!(count(7usize), 7);
    assert_eq!(count(-1i32), 0);
}

// ----- Values out ---------------------------------------------------------------------------

#[test]
fn out_writes_and_refuses_null() {
    let mut slot = 0u64;
    // SAFETY: null, or `slot`.
    unsafe {
        let out = Out::new(&raw mut slot).expect("a real pointer");
        out.write(9);
        assert!(Out::<u64>::new(ptr::null_mut()).is_none());
    }
    assert_eq!(slot, 9);
}

#[test]
fn out_writes_into_uninitialised_memory_without_reading_it() {
    let mut slot = std::mem::MaybeUninit::<[f32; 3]>::uninit();
    // SAFETY: `slot` is writable; `Out::write` never reads the old value.
    unsafe {
        Out::new(slot.as_mut_ptr())
            .expect("a real pointer")
            .write([1.0, 2.0, 3.0]);
        assert_eq!(slot.assume_init(), [1.0, 2.0, 3.0]);
    }
}

#[test]
fn opt_out_writes_where_it_can_and_says_so() {
    let mut slot = 0i32;
    // SAFETY: null, or `slot`.
    unsafe {
        let out = OptOut::new(&raw mut slot);
        assert!(out.is_some());
        assert!(out.set(-3));
        let none = OptOut::<i32>::new(ptr::null_mut());
        assert!(!none.is_some());
        assert!(!none.set(4));
        assert!(none.get().is_none());
    }
    assert_eq!(slot, -3);
}

#[test]
fn in_out_reads_then_writes() {
    let mut slot = 20u32;
    // SAFETY: null, or `slot`.
    unsafe {
        let value = InOut::new(&raw mut slot).expect("a real pointer");
        value.set(value.get() + 1);
        assert!(InOut::<u32>::new(ptr::null_mut()).is_none());
    }
    assert_eq!(slot, 21);
}

#[test]
fn text_out_copies_what_fits_and_returns_the_whole_length() {
    let mut buffer = [b'.'; 8];
    // SAFETY: null, or `buffer` with a capacity within it.
    unsafe {
        let out = TextOut::new(buffer.as_mut_ptr().cast(), 8);
        assert_eq!(out.put("lantern"), 7);
        assert_eq!(&buffer, b"lantern.", "no terminator is written");

        let short = TextOut::new(buffer.as_mut_ptr().cast(), 3);
        assert_eq!(
            short.put("crowbar"),
            7,
            "the whole length, so the module can ask again"
        );
        assert_eq!(&buffer, b"crotern.");
        assert_eq!(short.capacity(), 3);

        // A capacity of 0 writes nothing; a null buffer only asks for the length.
        assert_eq!(TextOut::new(buffer.as_mut_ptr().cast(), 0).put("zz"), 2);
        let null = TextOut::new(ptr::null_mut(), 100);
        assert_eq!(null.put("length only"), 11);
        assert_eq!(null.capacity(), 0);
        assert!(!null.is_some());
        // Truncation counts bytes, as the hand-written shims did, even inside a character.
        let mut two = [0u8; 2];
        assert_eq!(TextOut::new(two.as_mut_ptr().cast(), 2).put("né!"), 4);
        assert_eq!(two, [b'n', 0xc3]);
    }
    assert_eq!(&buffer, b"crotern.");
}

#[test]
fn slice_out_fills_what_fits() {
    let mut out = [0u32; 3];
    // SAFETY: null, or `out` with a capacity within it.
    unsafe {
        let slice = SliceOut::new(out.as_mut_ptr(), 3);
        assert_eq!(slice.len(), 3);
        assert_eq!(slice.fill([7, 8, 9, 10, 11]), 3, "as many as fit");
        assert!(!slice.set(3, 99), "past the capacity");
        assert!(slice.set(1, 80));

        let short = SliceOut::new(out.as_mut_ptr(), 2);
        assert_eq!(short.fill([1]), 1);

        let null = SliceOut::<u32>::new(ptr::null_mut(), 5);
        assert!(null.is_empty());
        assert!(!null.is_some());
        assert_eq!(null.fill([1, 2]), 0);
        assert!(!null.set(0, 1));
    }
    assert_eq!(out, [1, 80, 9]);
}

// ----- Versioned structs ----------------------------------------------------------------------

/// Version 2 of a struct: version 1 ended after `radius` (8 bytes), version 2 added `height`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct ShapeV2 {
    struct_size: u32,
    radius: f32,
    height: f32,
}

// SAFETY: `#[repr(C)]`, a `u32` first, all-zero valid, 4 <= 8 <= 12.
unsafe impl Versioned for ShapeV2 {
    const FIRST_SIZE: u32 = 8;
}

/// What a module built against version 1 passes.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
struct ShapeV1 {
    struct_size: u32,
    radius: f32,
}

/// What a module built against a future version 3 passes.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
struct ShapeV3 {
    struct_size: u32,
    radius: f32,
    height: f32,
    sides: u32,
}

#[test]
fn a_sized_struct_from_an_older_module_reads_its_new_fields_as_zero() {
    let old = ShapeV1 {
        struct_size: size_of::<ShapeV1>() as u32,
        radius: 2.0,
    };
    // SAFETY: `old` is readable for its own `struct_size`.
    let read = unsafe { sized_in(ptr::from_ref(&old).cast::<ShapeV2>()) };
    assert_eq!(
        read,
        Some(ShapeV2 {
            struct_size: 8,
            radius: 2.0,
            height: 0.0,
        })
    );
}

#[test]
fn a_sized_struct_from_a_newer_module_is_read_up_to_the_hosts_size() {
    let new = ShapeV3 {
        struct_size: size_of::<ShapeV3>() as u32,
        radius: 1.0,
        height: 3.0,
        sides: 6,
    };
    // SAFETY: `new` is readable for its own `struct_size`.
    let read = unsafe { sized_in(ptr::from_ref(&new).cast::<ShapeV2>()) };
    assert_eq!(
        read,
        Some(ShapeV2 {
            struct_size: 16,
            radius: 1.0,
            height: 3.0,
        }),
        "the module's size is kept, its extra field ignored"
    );
}

#[test]
fn a_sized_struct_too_small_or_null_is_refused() {
    let tiny = ShapeV1 {
        struct_size: 4,
        radius: 2.0,
    };
    let zero = ShapeV1 {
        struct_size: 0,
        radius: 2.0,
    };
    let mut out_tiny = tiny;
    // SAFETY: null, or readable (and writable) structs.
    unsafe {
        assert_eq!(sized_in(ptr::from_ref(&tiny).cast::<ShapeV2>()), None);
        assert_eq!(sized_in(ptr::from_ref(&zero).cast::<ShapeV2>()), None);
        assert_eq!(sized_in(ptr::null::<ShapeV2>()), None);
        assert!(SizedOut::new((&raw mut out_tiny).cast::<ShapeV2>()).is_none());
        assert!(SizedOut::<ShapeV2>::new(ptr::null_mut()).is_none());
    }
    assert_eq!(out_tiny, tiny, "a refused struct is not written");
}

#[test]
fn a_sized_out_writes_only_what_the_module_has_room_for() {
    let host_value = ShapeV2 {
        struct_size: size_of::<ShapeV2>() as u32,
        radius: 5.0,
        height: 7.0,
    };

    // An older module: only `radius` is written, and its size stays its own.
    let mut old = [
        ShapeV1 {
            struct_size: size_of::<ShapeV1>() as u32,
            radius: 0.0,
        },
        // A neighbour the write must not reach.
        ShapeV1 {
            struct_size: 77,
            radius: 77.0,
        },
    ];
    // SAFETY: `old[0]` is writable for its own `struct_size`.
    unsafe {
        let out = SizedOut::new(old.as_mut_ptr().cast::<ShapeV2>()).expect("version 1");
        assert_eq!(out.caller_size(), 8);
        out.write(host_value);
    }
    assert_eq!(
        old,
        [
            ShapeV1 {
                struct_size: 8,
                radius: 5.0,
            },
            ShapeV1 {
                struct_size: 77,
                radius: 77.0,
            },
        ]
    );

    // A newer module: everything the host has, and the module's own field left alone.
    let mut new = ShapeV3 {
        struct_size: size_of::<ShapeV3>() as u32,
        radius: 0.0,
        height: 0.0,
        sides: 9,
    };
    // SAFETY: `new` is writable for its own `struct_size`.
    unsafe {
        SizedOut::new((&raw mut new).cast::<ShapeV2>())
            .expect("version 3")
            .write(host_value);
    }
    assert_eq!(
        new,
        ShapeV3 {
            struct_size: 16,
            radius: 5.0,
            height: 7.0,
            sides: 9,
        }
    );
}

// ----- The panic guard ----------------------------------------------------------------------

#[test]
fn a_panic_returns_the_default() {
    assert_eq!(guard(3, || 4), 4);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let caught = guard(3, || panic!("an engine function panicked"));
    std::panic::set_hook(previous);
    assert_eq!(caught, 3);
}

// ----- Strict slices and lossy text ---------------------------------------------------------

#[test]
fn a_strict_slice_refuses_null_with_a_count() {
    let values = [1u16, 2];
    // SAFETY: null, or `values` with a count within it.
    unsafe {
        assert_eq!(strict_slice_in(values.as_ptr(), 2), Some(&[1, 2][..]));
        assert_eq!(strict_slice_in(ptr::null::<u16>(), 0), Some(&[][..]));
        assert_eq!(strict_slice_in(values.as_ptr(), 0), Some(&[][..]));
        assert_eq!(strict_slice_in(ptr::null::<u16>(), 2), None);
    }
}

#[test]
fn lossy_text_is_never_refused() {
    // SAFETY: null, or the arrays beside them.
    unsafe {
        assert_eq!(lossy_in(chars(b"hello"), 5), "hello");
        assert_eq!(
            lossy_in(ptr::null(), 9),
            "",
            "null is empty whatever its length"
        );
        assert_eq!(lossy_in(chars(&[b'a', 0xff, b'b']), 3), "a\u{fffd}b");
        assert_eq!(lossy_in(chars(b"x"), usize::MAX), "");
    }
}

// ----- Tagged values ------------------------------------------------------------------------

fn value(type_: u32, data: AckeeValueData) -> AckeeValue {
    AckeeValue {
        type_,
        _reserved: 0,
        data,
    }
}

#[test]
fn a_value_is_read_by_its_tag() {
    let text = "torch";
    let string = AckeeStr {
        data: chars(text.as_bytes()),
        length: text.len(),
    };
    let cases = [
        (
            value(ACKEE_PROPERTY_BOOL, AckeeValueData { boolean: true }),
            Some(Value::Bool(true)),
        ),
        (
            value(ACKEE_PROPERTY_I32, AckeeValueData { i32_: -4 }),
            Some(Value::I32(-4)),
        ),
        (
            value(ACKEE_PROPERTY_ENUM, AckeeValueData { i32_: 2 }),
            Some(Value::Enum(2)),
        ),
        (
            value(ACKEE_PROPERTY_U64, AckeeValueData { u64_: 9 }),
            Some(Value::U64(9)),
        ),
        (
            value(ACKEE_PROPERTY_F64, AckeeValueData { f64_: 0.5 }),
            Some(Value::F64(0.5)),
        ),
        (
            value(
                ACKEE_PROPERTY_VEC3,
                AckeeValueData {
                    vec3: AckeeVec3 {
                        x: 1.0,
                        y: 2.0,
                        z: 3.0,
                    },
                },
            ),
            Some(Value::Vec3([1.0, 2.0, 3.0])),
        ),
        (
            value(
                ACKEE_PROPERTY_COLOR,
                AckeeValueData {
                    vec4: [0.1, 0.2, 0.3, 0.4],
                },
            ),
            Some(Value::Color([0.1, 0.2, 0.3, 0.4])),
        ),
        (
            value(ACKEE_PROPERTY_STRING, AckeeValueData { string }),
            Some(Value::String("torch")),
        ),
        (
            value(ACKEE_PROPERTY_ASSET, AckeeValueData { string }),
            Some(Value::Asset("torch")),
        ),
        // A tag that cannot be passed as a value, and one nobody defined.
        (value(ACKEE_PROPERTY_MAT4, AckeeValueData { u64_: 0 }), None),
        (value(99, AckeeValueData { u64_: 0 }), None),
    ];
    for (raw, expected) in cases {
        // SAFETY: each tag names the member set above, and the string is `text`.
        assert_eq!(unsafe { value_of(&raw) }, expected, "tag {}", raw.type_);
    }
}

#[test]
fn a_value_s_text_follows_the_old_readers_rules() {
    let null_long = AckeeStr {
        data: ptr::null(),
        length: 5,
    };
    let bad = [0xffu8];
    let bad = AckeeStr {
        data: chars(&bad),
        length: 1,
    };
    // SAFETY: null, or `bad`.
    unsafe {
        assert_eq!(
            value_of(&value(
                ACKEE_PROPERTY_STRING,
                AckeeValueData { string: null_long }
            )),
            Some(Value::String("")),
            "null text is empty whatever its length"
        );
        assert_eq!(
            value_of(&value(
                ACKEE_PROPERTY_STRING,
                AckeeValueData { string: bad }
            )),
            None
        );
        assert_eq!(value_in(ptr::null()), None);
        let one = value(ACKEE_PROPERTY_U32, AckeeValueData { u32_: 3 });
        assert_eq!(value_in(&one), Some(Value::U32(3)));
    }
}

#[test]
fn values_are_read_one_at_a_time() {
    let array = [
        value(ACKEE_PROPERTY_I64, AckeeValueData { i64_: 7 }),
        value(77, AckeeValueData { i64_: 0 }),
    ];
    // SAFETY: null, or `array` with a count within it.
    unsafe {
        let values = Values::new(array.as_ptr(), 2);
        assert_eq!(values.len(), 2);
        assert_eq!(values.get(0), Some(Value::I64(7)));
        assert_eq!(values.get(1), None, "an unknown tag");
        assert_eq!(values.get(2), None, "past the end");
        assert_eq!(values.type_of(1), Some(77));
        assert_eq!(
            values.iter().collect::<Vec<_>>(),
            [Some(Value::I64(7)), None]
        );
        assert!(Values::new(ptr::null(), 3).is_empty());
    }
}

// ----- Structs and arrays that carry text -----------------------------------------------------

#[test]
fn a_struct_s_text_fields_decode_on_demand() {
    let (path, key) = ("tables/loot.ron", "chest");
    let bad = [0xc3u8];
    let cell = AckeeTableRef {
        path: chars(path.as_bytes()),
        path_length: path.len(),
        key: chars(key.as_bytes()),
        key_length: key.len(),
        column: chars(&bad),
        column_length: 1,
    };
    // SAFETY: null, or `cell`, whose text is the strings beside it.
    unsafe {
        let read = TextIn::new(&cell).expect("a real pointer");
        assert_eq!(read.text(0), Some("tables/loot.ron"));
        assert_eq!(read.text(1), Some("chest"));
        assert_eq!(read.text(2), None, "bad UTF-8");
        assert_eq!(read.text(3), None, "no such field");
        assert_eq!(read.value().key_length, 5);
        assert!(TextIn::<AckeeTableRef>::new(ptr::null()).is_none());
    }
}

#[test]
fn an_array_of_strings_decodes_each_alone() {
    let (a, b) = ("name", "Ada");
    let texts = [
        AckeeStr {
            data: chars(a.as_bytes()),
            length: a.len(),
        },
        AckeeStr {
            data: ptr::null(),
            length: 0,
        },
        AckeeStr {
            data: ptr::null(),
            length: 3,
        },
        AckeeStr {
            data: chars(b.as_bytes()),
            length: b.len(),
        },
    ];
    // SAFETY: null, or `texts` with a count within it.
    unsafe {
        let all = Texts::new(texts.as_ptr(), 4);
        assert_eq!(
            all.iter().collect::<Vec<_>>(),
            [Some("name"), Some(""), None, Some("Ada")]
        );
        assert_eq!(all.get(4), None);
        assert!(Texts::new(ptr::null(), 2).is_empty());
    }
}

// ----- The host's own memory (ABI 1.51) -----------------------------------------------------

/// The safe constructors graph nodes use to call an engine function as a module would: the same
/// writes, the same truncation, the same counts, into the host's own memory.
#[test]
fn outs_over_the_hosts_own_memory_write_as_a_modules_do() {
    let mut value = 0u32;
    Out::to(&mut value).write(7);
    assert_eq!(value, 7);
    assert!(OptOut::to(Some(&mut value)).set(9));
    assert_eq!(value, 9);
    assert!(!OptOut::<u32>::to(None).set(1));
    let inout = InOut::to(&mut value);
    inout.set(inout.get() + 1);
    assert_eq!(value, 10);

    let mut buffer = [0u8; 4];
    assert_eq!(TextOut::to(&mut buffer).put("ackee"), 5, "the whole length");
    assert_eq!(&buffer, b"acke", "as much as fits");
    assert_eq!(TextOut::none().put("ackee"), 5);
    assert!(!TextOut::none().is_some());
    assert_eq!(TextOut::to(&mut []).capacity(), 0);

    let mut values = [0u32; 2];
    let out = SliceOut::to(&mut values);
    assert_eq!(out.fill([1, 2, 3]), 2);
    assert!(!out.set(2, 4));
    assert_eq!(values, [1, 2]);
    assert!(SliceOut::<u32>::none().is_empty());
}

#[test]
fn a_sized_out_over_the_hosts_own_struct_writes_all_of_it() {
    let mut shape = ShapeV2 {
        struct_size: size_of::<ShapeV2>() as u32,
        ..ShapeV2::default()
    };
    let out = SizedOut::to(&mut shape);
    assert_eq!(out.caller_size(), size_of::<ShapeV2>());
    out.write(ShapeV2 {
        struct_size: 0,
        radius: 2.0,
        height: 3.0,
    });
    assert_eq!(
        (shape.struct_size, shape.radius, shape.height),
        (size_of::<ShapeV2>() as u32, 2.0, 3.0),
        "everything but the size"
    );
}
