//! Attribute macro for registering function-built Maxwell specifications.

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{ItemFn, parse_macro_input};

fn spec_path() -> TokenStream2 {
    match crate_name("maxwell-spec") {
        Ok(FoundCrate::Itself) => quote!(::maxwell_spec),
        Ok(FoundCrate::Name(name)) => {
            let ident = format_ident!("{}", name.replace('-', "_"));
            quote!(::#ident)
        }
        Err(_) => match crate_name("maxwell") {
            Ok(FoundCrate::Itself) => quote!(crate::spec),
            Ok(FoundCrate::Name(name)) => {
                let ident = format_ident!("{}", name.replace('-', "_"));
                quote!(::#ident::spec)
            }
            Err(_) => quote!(::maxwell_spec),
        },
    }
}

/// Register a `fn() -> Spec` suite with Maxwell's native harness.
///
/// The module path and function name become the outer describe group; every
/// example built by the function becomes a separate leaf. The function is
/// called when listing and again when running a leaf, so it should only build
/// the spec tree, never execute test bodies.
#[proc_macro_attribute]
pub fn spec(args: TokenStream, item: TokenStream) -> TokenStream {
    if !args.is_empty() {
        return syn::Error::new(
            proc_macro2::Span::call_site(),
            "`spec` does not take arguments; configure examples with function calls",
        )
        .to_compile_error()
        .into();
    }
    let input = parse_macro_input!(item as ItemFn);
    let sp = spec_path();
    let ident = input.sig.ident.clone();
    let ident_string = ident.to_string();
    let inner_ident = format_ident!("__maxwell_spec_impl_{}", ident);
    let list_fn = format_ident!("__maxwell_spec_list_{}", ident);
    let run_fn = format_ident!("__maxwell_spec_run_{}", ident);
    let static_name = format_ident!("__MAXWELL_SPEC_{}", ident_string.to_uppercase());
    let vis = input.vis.clone();
    let attrs = input.attrs.clone();
    let output = input.sig.output.clone();
    let block = input.block.clone();

    if input.sig.asyncness.is_some()
        || !input.sig.inputs.is_empty()
        || !input.sig.generics.params.is_empty()
        || input.sig.unsafety.is_some()
    {
        return syn::Error::new_spanned(
            &input.sig,
            "`#[spec]` must be applied to a plain `fn() -> Spec` function with no arguments or generics",
        )
        .to_compile_error()
        .into();
    }

    let inner_attrs: Vec<syn::Attribute> = attrs
        .iter()
        .filter(|attr| !attr.path().is_ident("doc"))
        .cloned()
        .collect();

    let expanded = quote! {
        #(#inner_attrs)*
        fn #inner_ident() #output #block

        #(#attrs)*
        #vis fn #ident() #output {
            let suite = #inner_ident();
            #sp::Spec::with_module(
                suite,
                ::std::format!("{}::{}", ::core::module_path!(), #ident_string),
            )
        }

        fn #list_fn() -> ::std::vec::Vec<#sp::__private::TestInfo> {
            let spec = #ident();
            #sp::__private::list_spec(&spec)
        }

        fn #run_fn(id: &str) -> ::core::option::Option<#sp::__private::RunReport> {
            let spec = #ident();
            #sp::__private::run_spec(spec, id)
        }

        static #static_name: #sp::__private::Registration = {
            unsafe extern "Rust" {
                static __maxwell_harness_present: u8;
            }
            // SAFETY: the symbol is emitted by `maxwell::main!()`. The
            // registration reference makes a missing harness a link error.
            static HARNESS_GUARD: &'static u8 = unsafe { &__maxwell_harness_present };
            #[#sp::__private::distributed_slice(#sp::__private::REGISTRATIONS)]
            #[linkme(crate = #sp::__private::linkme)]
            static REGISTRATION: #sp::__private::Registration =
                #sp::__private::Registration {
                    list: #list_fn,
                    run: #run_fn,
                    harness_guard: HARNESS_GUARD,
                };
            REGISTRATION
        };
    };
    expanded.into()
}
