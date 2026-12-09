// crates/exert/src/validate.rs
use crate::types::{ExertErr, ExertResult};

pub trait BareOps<U: ?Sized = Self> {
    fn eq_check(&self, user: &U) -> Result<bool, &'static str>;
    fn within_check(&self, user: &U) -> Result<bool, &'static str>;
}

pub fn op_equal<T: PartialEq + ?Sized>(expected: &T, actual: &T) -> bool {
    expected == actual
}

pub fn op_within<T: PartialOrd>(lo: &T, hi: &T, actual: &T) -> Result<bool, &'static str> {
    if lo <= hi {
        Ok(actual >= lo && actual <= hi)
    } else {
        Err("E_BAD_BOUNDS")
    }
}

pub fn validate<A, U, R>(op: &str, store_args: &A, user_arg: &U) -> ExertResult<R>
where
    A: BareOps<U>,
    U: ?Sized,
    R: for<'a> From<&'a U>,
{
    let bad = |err: &'static str| ExertErr {
        code: 11,
        err,
        resp: None,
    };
    let gate = |ok: bool, code: i32, err: &'static str| {
        if ok {
            Ok(R::from(user_arg))
        } else {
            Err(ExertErr {
                code,
                err,
                resp: Some(R::from(user_arg)),
            })
        }
    };

    match op {
        "equal" => gate(store_args.eq_check(user_arg).map_err(bad)?, 1, "E_EQUAL"),
        "not.equal" => gate(
            !store_args.eq_check(user_arg).map_err(bad)?,
            2,
            "E_NOT_EQUAL",
        ),
        "within" => gate(
            store_args.within_check(user_arg).map_err(bad)?,
            3,
            "E_WITHIN",
        ),
        "not.within" => gate(
            !store_args.within_check(user_arg).map_err(bad)?,
            4,
            "E_NOT_WITHIN",
        ),
        _ => Err(ExertErr {
            code: 404,
            err: "E_UNKNOWN_OP",
            resp: None,
        }),
    }
}

pub trait Validator<A, U: ?Sized = A, R = U> {
    fn validate(&self, op: &str, store_args: &A, user_arg: &U) -> ExertResult<R>;
}
