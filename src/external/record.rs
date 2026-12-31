//! Map explicitly selected Askama view fields to the checked interpreter.
//! The type comes from the Rust field, even for empty lists and absent options.
//! Use [`crate::expose!`] to define records. Its implementation details are
//! internal and may change with the interpreter.
pub use super::schema::{Data, Type};
pub use crate::expose;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

#[doc(hidden)]
#[derive(PartialEq, Eq)]
pub struct Definition {
    pub name: &'static str,
    pub fields: &'static [(&'static str, Type)],
    pub methods: &'static [(&'static str, &'static [Type], Type)],
}

impl std::fmt::Debug for Definition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

#[doc(hidden)]
pub trait Access {
    fn field(&self, key: &str) -> Data<'_>;
    fn call(&self, key: &str, args: &[Data<'_>]) -> Data<'_>;
}

/// Static template type and borrowed value of a field or page.
pub trait Expose {
    const TYPE: Type;
    fn data(&self) -> Data<'_>;
}

#[doc(hidden)]
pub const fn field_type<T, F: Expose>(_: fn(&T) -> &F) -> Type {
    F::TYPE
}

impl<T: Expose + ?Sized> Expose for &T {
    const TYPE: Type = T::TYPE;
    fn data(&self) -> Data<'_> {
        (**self).data()
    }
}

impl Expose for str {
    const TYPE: Type = Type::Text;
    fn data(&self) -> Data<'_> {
        Data::text(self)
    }
}

impl Expose for String {
    const TYPE: Type = Type::Text;
    fn data(&self) -> Data<'_> {
        self.as_str().data()
    }
}

impl Expose for bool {
    const TYPE: Type = Type::Bool;
    fn data(&self) -> Data<'_> {
        Data::Bool(*self)
    }
}

impl Expose for u64 {
    const TYPE: Type = Type::Int;
    fn data(&self) -> Data<'_> {
        Data::Int(*self)
    }
}

impl<T: Expose> Expose for Option<T> {
    const TYPE: Type = Type::Optional(&T::TYPE);
    fn data(&self) -> Data<'_> {
        Data::optional(self.as_ref().map(Expose::data))
    }
}

macro_rules! sequence {
    ($($ty:ty),*) => {$(
        impl<T: Expose> Expose for $ty {
            const TYPE: Type = Type::List(&T::TYPE);
            fn data(&self) -> Data<'_> { Data::list(self.iter().map(Expose::data)) }
        }
    )*};
}
sequence!(Vec<T>, [T], BTreeSet<T>);

impl<K: Expose, V: Expose> Expose for (K, V) {
    const TYPE: Type = Type::Pair(&K::TYPE, &V::TYPE);
    fn data(&self) -> Data<'_> {
        Data::Pair(Rc::new((self.0.data(), self.1.data())))
    }
}

impl<K: Expose, V: Expose> Expose for BTreeMap<K, V> {
    const TYPE: Type = Type::List(&<(K, V)>::TYPE);
    fn data(&self) -> Data<'_> {
        Data::list(
            self.iter()
                .map(|(k, v)| Data::Pair(Rc::new((k.data(), v.data())))),
        )
    }
}

/// Expose selected fields and methods to the checked interpreter.
/// Rust checks the field types and method calls at compile time.
///
/// ```
/// use smithplates_codegen_core::expose;
/// struct Page<'a> { title: &'a str, items: Vec<String> }
/// expose!(Page<'_> { title, items });
/// struct Data { page: Page<'static> }
/// expose!(Data { page });
/// ```
#[macro_export]
macro_rules! expose {
    ($ty:ty { $($field:ident),* $(,)? }
        $(methods { $($method:ident),* $(,)? })?
        $(computed { $($computed:ident : $kind:ident),* $(,)? })?
    ) => {
        const _: () = {
            impl $crate::external::record::Expose for $ty {
                const TYPE: $crate::external::record::Type =
                    $crate::external::record::Type::Record(&$crate::external::record::Definition {
                    name: stringify!($ty),
                    fields: &[$((stringify!($field), $crate::external::record::field_type(|value: &Self| &value.$field))),*],
                    methods: &[
                        $($((stringify!($method), &[$crate::expose!(@type Text)], $crate::expose!(@type Text)),)*)?
                        $($((stringify!($computed), &[], $crate::expose!(@type $kind)),)*)?
                    ],
                });
                fn data(&self) -> $crate::external::record::Data<'_> {
                    $crate::external::record::Data::Record(self)
                }
            }
            impl $crate::external::record::Access for $ty {
                fn field(&self, key: &str) -> $crate::external::record::Data<'_> {
                    match key {
                        $(stringify!($field) => $crate::external::record::Expose::data(&self.$field),)*
                        _ => unreachable!("checked field"),
                    }
                }
                fn call(&self, key: &str, _args: &[$crate::external::record::Data<'_>]) -> $crate::external::record::Data<'_> {
                    match key {
                        $($(stringify!($method) => $crate::external::record::Data::text(self.$method(_args[0].as_str())),)*)?
                        $($(stringify!($computed) => $crate::expose!(@value $kind self.$computed()),)*)?
                        _ => unreachable!("checked method"),
                    }
                }
            }
        };
    };
    (@type TextList) => { $crate::external::record::Type::List(&$crate::external::record::Type::Text) };
    (@type $kind:ident) => { $crate::external::record::Type::$kind };
    (@value Text $value:expr) => { $crate::external::record::Data::text($value) };
    (@value Bool $value:expr) => { $crate::external::record::Data::Bool($value) };
    (@value TextList $value:expr) => {
        $crate::external::record::Data::list($value.into_iter().map($crate::external::record::Data::text))
    };
}
