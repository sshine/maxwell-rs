//! Implementation details for `maxwell-prop`'s `prop!` and `for_all!`
//! macros. These procedural macros are re-exported under hidden names and
//! wrapped by `macro_rules!` macros that bring the crate's helper items into
//! scope, so generated code works through re-exports such as `maxwell::prop`.

use proc_macro::TokenStream;
use proc_macro2::{Group, Ident, Span, TokenStream as TokenStream2, TokenTree};
use quote::{quote, quote_spanned};
use syn::parse::{Parse, ParseStream};
use syn::{Attribute, Block, Expr, ExprMacro, Local, Pat, Stmt};

/// Rewrites the reserved keyword `gen` (Rust 2024) into the raw identifier
/// `r#gen`, so `gen::vec(...)` works inside property macros.
fn rewrite_gen_tokens(input: TokenStream2) -> TokenStream2 {
    input
        .into_iter()
        .map(|tree| match tree {
            TokenTree::Ident(ident) if ident.to_string() == "gen" => {
                TokenTree::Ident(Ident::new_raw("gen", ident.span()))
            }
            TokenTree::Group(group) => {
                let mut rewritten = Group::new(
                    group.delimiter(),
                    rewrite_gen_tokens(group.stream()),
                );
                rewritten.set_span(group.span());
                TokenTree::Group(rewritten)
            }
            other => other,
        })
        .collect()
}

struct BlockInput(Vec<Stmt>);

impl Parse for BlockInput {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        Ok(BlockInput(Block::parse_within(input)?))
    }
}

fn parse_expr_with_optional_comma(tokens: TokenStream2) -> syn::Result<Expr> {
    struct ExprInput(Expr);
    impl Parse for ExprInput {
        fn parse(input: ParseStream) -> syn::Result<Self> {
            let expr: Expr = input.parse()?;
            if input.peek(syn::Token![,]) {
                let _: syn::Token![,] = input.parse()?;
            }
            if !input.is_empty() {
                return Err(input.error("unexpected tokens after expression"));
            }
            Ok(ExprInput(expr))
        }
    }
    let parsed: ExprInput = syn::parse2(tokens)?;
    Ok(parsed.0)
}

fn for_all_macro_expr(mac: &ExprMacro) -> syn::Result<Option<Expr>> {
    let Some(last) = mac.mac.path.segments.last() else {
        return Ok(None);
    };
    if last.ident != "for_all" {
        return Ok(None);
    }
    let expr = parse_expr_with_optional_comma(mac.mac.tokens.clone())?;
    Ok(Some(expr))
}

fn bind_parts(local: &Local) -> syn::Result<Option<(Pat, Option<syn::Type>, Expr)>> {
    let Some(init) = &local.init else {
        return Ok(None);
    };
    let Expr::Macro(mac) = &*init.expr else {
        return Ok(None);
    };
    let Some(gen_expr) = for_all_macro_expr(mac)? else {
        return Ok(None);
    };
    let (pat, ty) = match &local.pat {
        Pat::Type(pat_type) => ((*pat_type.pat).clone(), Some((*pat_type.ty).clone())),
        other => (other.clone(), None),
    };
    Ok(Some((pat, ty, gen_expr)))
}

/// An already-bound generated value that must be re-bound from its shared
/// handle in nested closures.
#[derive(Clone)]
struct Binding {
    pat: Pat,
    ty: Option<syn::Type>,
    attrs: Vec<Attribute>,
    value: Ident,
}

impl Binding {
    fn rebind(&self) -> TokenStream2 {
        let pat = &self.pat;
        let value = &self.value;
        let attrs = &self.attrs;
        match &self.ty {
            Some(ty) => quote_spanned! { value.span() =>
                #(#attrs)*
                #[allow(unused_variables)]
                let #pat: &#ty = &*#value;
            },
            None => quote_spanned! { value.span() =>
                #(#attrs)*
                #[allow(unused_variables)]
                let #pat = &*#value;
            },
        }
    }
}

fn transform_block(
    stmts: Vec<Stmt>,
    active: &[Binding],
    counter: &mut usize,
) -> syn::Result<TokenStream2> {
    if let Some(index) = stmts
        .iter()
        .position(|stmt| matches!(stmt, Stmt::Local(local) if bind_parts(local).ok().flatten().is_some()))
    {
        let Stmt::Local(local) = &stmts[index] else {
            unreachable!()
        };
        let (pat, ty, gen_expr) = bind_parts(local)?.expect("checked above");
        let before = &stmts[..index];
        let rest = stmts[index + 1..].to_vec();

        let id = *counter;
        *counter += 1;
        let value = Ident::new(
            &format!("__maxwell_prop_value_{id}"),
            Span::mixed_site(),
        );
        let previous_tuple = Ident::new(
            &format!("__maxwell_prop_previous_{id}"),
            Span::mixed_site(),
        );

        let mut new_active = active.to_vec();
        new_active.push(Binding {
            pat,
            ty,
            attrs: local.attrs.clone(),
            value: value.clone(),
        });

        let rest_tokens = transform_block(rest, &new_active, counter)?;

        let previous_values: Vec<&Ident> =
            active.iter().map(|binding| &binding.value).collect();
        let clone_previous = if previous_values.is_empty() {
            quote! {}
        } else {
            quote! {
                let #previous_tuple = (#(::std::rc::Rc::clone(&#previous_values),)*);
            }
        };
        let restore_previous: Vec<TokenStream2> = previous_values
            .iter()
            .enumerate()
            .map(|(index, ident)| {
                let index = syn::Index::from(index);
                quote! {
                    let #ident = ::std::rc::Rc::clone(&#previous_tuple.#index);
                }
            })
            .collect();
        let rebinds: Vec<TokenStream2> = new_active.iter().map(Binding::rebind).collect();
        return Ok(quote! {
            {
                #(#before)*
                #clone_previous
                (#gen_expr).for_all().and_then_rc(move |#value| {
                    #(#restore_previous)*
                    #(#rebinds)*
                    #rest_tokens
                })
            }
        });
    }

    // No generator bindings remain. The closure we live in was typed as
    // returning `Property<()>`, and assertion macros expand to early returns
    // or to `Property::pass()`.
    let has_trailing_expr = matches!(stmts.last(), Some(Stmt::Expr(_, None)));
    if has_trailing_expr {
        Ok(quote! {
            {
                #(#stmts)*
            }
        })
    } else {
        Ok(quote! {
            {
                #(#stmts)*
                __maxwell_prop::Property::<()>::pass()
            }
        })
    }
}

/// Implementation of `prop!`.
#[proc_macro]
pub fn __prop_impl(input: TokenStream) -> TokenStream {
    let rewritten = rewrite_gen_tokens(input.into());
    let parsed: BlockInput = match syn::parse2(rewritten) {
        Ok(parsed) => parsed,
        Err(error) => return error.to_compile_error().into(),
    };
    let mut counter = 0usize;
    let body = match transform_block(parsed.0, &[], &mut counter) {
        Ok(body) => body,
        Err(error) => return error.to_compile_error().into(),
    };
    let span = Span::call_site();
    let expanded = quote_spanned! { span =>
        #[allow(unreachable_code)]
        (move || -> __maxwell_prop::Property<()> {
            #body
        })()
    };
    expanded.into()
}

/// Implementation of `for_all!`.
#[proc_macro]
pub fn __for_all_impl(input: TokenStream) -> TokenStream {
    let rewritten = rewrite_gen_tokens(input.into());
    match parse_expr_with_optional_comma(rewritten) {
        Ok(expr) => quote! { (#expr).for_all() }.into(),
        Err(error) => error.to_compile_error().into(),
    }
}
