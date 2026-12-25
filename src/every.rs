/// An enum with the list of all it has, `ALL`, in the order they stand here: a new one can't be
/// forgotten in the list.
macro_rules! every {
    ($(#[$about:meta])* $vis:vis enum $name:ident { $($(#[$doc:meta])* $one:ident),* $(,)? }) => {
        $(#[$about])*
        $vis enum $name { $($(#[$doc])* $one),* }

        impl $name {
            pub const ALL: [$name; [$(stringify!($one)),*].len()] = [$($name::$one),*];
        }
    };
}
pub(crate) use every;
