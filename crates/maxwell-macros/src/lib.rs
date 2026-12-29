//! Procedural attributes for Maxwell tests.
//!
//! The attribute is named `test` on purpose: `use maxwell::test;` shadows the
//! built-in attribute in that module, so existing test source can stay as it
//! was. `#[maxwell::test]` is the explicit spelling.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{ItemFn, LitStr, Meta};

#[derive(Default)]
struct TestAttrs {
    ignore: Option<String>,
    should_panic: bool,
    expected_panic: Option<String>,
    tokio: bool,
}

fn parse_ignore(meta: &Meta) -> Option<String> {
    if !meta.path().is_ident("ignore") {
        return None;
    }
    match meta {
        Meta::Path(_) => Some(String::new()),
        Meta::NameValue(value) => match &value.value {
            syn::Expr::Lit(expr) => match &expr.lit {
                syn::Lit::Str(text) => Some(text.value()),
                _ => Some(String::new()),
            },
            _ => Some(String::new()),
        },
        Meta::List(_) => Some(String::new()),
    }
}

fn parse_should_panic(meta: &Meta) -> Option<Option<String>> {
    if !meta.path().is_ident("should_panic") {
        return None;
    }
    match meta {
        Meta::Path(_) => Some(None),
        Meta::List(list) => {
            let mut expected = None;
            let _ = list.parse_nested_meta(|nested| {
                if nested.path.is_ident("expected") {
                    if let Ok(value) = nested.value()?.parse::<LitStr>() {
                        expected = Some(value.value());
                    }
                }
                Ok(())
            });
            Some(expected)
        }
        Meta::NameValue(_) => Some(None),
    }
}

/// Marks a function as a native Maxwell test.
///
/// Supported forms:
/// - `#[test] fn name()` or `#[maxwell::test] fn name()`
/// - `fn name() -> Result<(), E>` where `E: Debug`
/// - `#[ignore]` / `#[ignore = "reason"]`
/// - `#[should_panic]` / `#[should_panic(expected = "...")]`
/// - `#[maxwell::test(tokio)] async fn name()` with the `tokio` feature enabled
///   on the `maxwell` facade.
#[proc_macro_attribute]
pub fn test(args: TokenStream, item: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(item as ItemFn);
    let mut attrs = TestAttrs::default();
    let arg_string = args.to_string();
    for arg in arg_string
        .split(',')
        .map(str::trim)
        .filter(|arg| !arg.is_empty())
    {
        if arg == "tokio" {
            attrs.tokio = true;
        } else {
            return syn::Error::new_spanned(
                &input.sig.ident,
                format!("unknown maxwell test option `{arg}` (supported: `tokio`)"),
            )
            .to_compile_error()
            .into();
        }
    }
    if input.sig.asyncness.is_some() && !attrs.tokio {
        return syn::Error::new_spanned(
            &input.sig.ident,
            "async tests need an explicit runtime: use #[maxwell::test(tokio)]",
        )
        .to_compile_error()
        .into();
    }

    let mut cleaned = input.clone();
    cleaned.attrs.retain(|attr| {
        if let Some(reason) = parse_ignore(&attr.meta) {
            attrs.ignore = Some(reason);
            false
        } else if let Some(expected) = parse_should_panic(&attr.meta) {
            attrs.should_panic = true;
            attrs.expected_panic = expected;
            false
        } else {
            true
        }
    });
    // A shadowed attribute may have been written above an ordinary `#[test]`
    // in unusual attribute orders. Consume it so rustc never sees two test
    // attributes on the same item.
    cleaned.attrs.retain(|attr| !attr.path().is_ident("test"));

    let ident = cleaned.sig.ident.clone();
    let ident_string = ident.to_string();
    let list_fn = format_ident!("__maxwell_list_{}", ident);
    let run_fn = format_ident!("__maxwell_run_{}", ident);
    let static_name = format_ident!("__MAXWELL_TEST_{}", ident.to_string().to_uppercase());
    let module_path = quote!(::core::module_path!());
    let full_id = quote!(::std::format!("{}::{}", #module_path, #ident_string));
    let file = quote!(::core::file!());
    let line = quote!(::core::line!());
    let ignore_reason = match &attrs.ignore {
        Some(reason) => quote!(::core::option::Option::Some(::std::string::String::from(#reason))),
        None => quote!(::core::option::Option::None),
    };
    let ignored = attrs.ignore.is_some();
    let should_panic = attrs.should_panic;
    let expected_panic = match &attrs.expected_panic {
        Some(expected) => quote!(::core::option::Option::Some(#expected)),
        None => quote!(::core::option::Option::None),
    };

    let call = if attrs.tokio {
        quote! {
            ::maxwell::__private::into_test_result(
                ::maxwell::__private::block_on_tokio(#ident())
            )
        }
    } else {
        quote! {
            ::maxwell::__private::into_test_result(#ident())
        }
    };

    let expanded = quote! {
        #cleaned

        fn #list_fn() -> ::std::vec::Vec<::maxwell::__private::TestInfo> {
            let id = #full_id;
            let mut info = ::maxwell::__private::TestInfo::new(
                id.clone(),
                #ident_string,
                #module_path,
            );
            info.file = ::std::string::String::from(#file);
            info.line = #line;
            info.ignored = #ignored;
            info.ignore_reason = #ignore_reason;
            info.should_panic = #should_panic;
            ::std::vec![info]
        }

        fn #run_fn(id: &str) -> ::core::option::Option<::maxwell::__private::RunReport> {
            let own_id = #full_id;
            if id != own_id {
                return ::core::option::Option::None;
            }
            let mut report = ::maxwell::__private::run_case(
                &own_id,
                #module_path,
                #should_panic,
                #expected_panic,
                move || { #call },
            );
            if report.status == ::maxwell::__private::Status::Failed {
                report.message.push_str(&::std::format!("\n  at {}:{}", #file, #line));
            }
            ::core::option::Option::Some(report)
        }

        static #static_name: ::maxwell::__private::Registration = {
            unsafe extern "Rust" {
                static __maxwell_harness_present: u8;
            }
            // SAFETY: the symbol is emitted by `maxwell::main!()`. Referencing
            // it from the registration makes a missing upstream harness a
            // link error instead of a silent zero-test run.
            static HARNESS_GUARD: &'static u8 = unsafe { &__maxwell_harness_present };
            #[::maxwell::__private::linkme::distributed_slice(::maxwell::__private::REGISTRATIONS)]
            #[linkme(crate = ::maxwell::__private::linkme)]
            static REGISTRATION: ::maxwell::__private::Registration =
                ::maxwell::__private::Registration {
                    list: #list_fn,
                    run: #run_fn,
                    harness_guard: HARNESS_GUARD,
                };
            REGISTRATION
        };
    };
    expanded.into()
}
