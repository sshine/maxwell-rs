//! Derive macros for `maxwell-prop`'s Validity-inspired support.
//!
//! Generated code resolves the property crate in the consuming package: a
//! direct `maxwell-prop` dependency is preferred, and a package that depends
//! only on the `maxwell` facade uses `::maxwell::prop`. The macros implement:
//!
//! * [`Validate`](macro@Validate) with field/variant path labels and optional
//!   `#[validate(skip)]` and `#[validate(rename = "...")]` attributes.
//! * [`GenUnchecked`](macro@GenUnchecked) structurally from the fields'
//!   unchecked generators, choosing equally among enum variants unless
//!   `#[gen_unchecked(weight = N)]` is given.
//! * [`GenValid`](macro@GenValid) structurally from the fields' valid
//!   generators, then filtering the whole shrink tree through `Validate`.
//!   `#[gen_valid(from = path)]` supplies a custom zero-argument generator
//!   function instead, skipping the default structural generator and filter.
//!
//! Deriving the generator traits requires field types to be `Clone` so that
//! unchanged fields can be shared across shrink branches.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use proc_macro_crate::{FoundCrate, crate_name};
use quote::{format_ident, quote};
use syn::visit::Visit;
use syn::{
    Attribute, Data, DataEnum, DeriveInput, Fields, GenericParam, Generics, Ident, LitInt, LitStr,
    Path, Type, Variant, parse_macro_input, parse_quote,
};

/// Derives `maxwell_prop::validity::Validate`.
///
/// Supports structs (named, tuple and unit), enums (named, tuple and unit
/// variants) and generic types. Fields are validated in order and failures
/// carry `field \`name\`` or `field at index N` path labels; enum failures add
/// a `variant \`Name\`` label. Unit variants and unit structs are valid.
#[proc_macro_derive(Validate, attributes(validate, gen_unchecked, gen_valid))]
pub fn derive_validate(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_validate(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives `maxwell_prop::validity::GenUnchecked`.
///
/// Structs and enum variants are generated field by field with the fields'
/// `GenUnchecked` generators. Enum variants are chosen uniformly unless a
/// variant carries `#[gen_unchecked(weight = N)]`. A container attribute
/// `#[gen_unchecked(from = path)]` calls `path()` instead.
#[proc_macro_derive(GenUnchecked, attributes(validate, gen_unchecked, gen_valid))]
pub fn derive_gen_unchecked(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_gen_unchecked(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives `maxwell_prop::validity::GenValid`.
///
/// By default builds the value structurally from the fields' `GenValid`
/// generators and filters the whole generation and shrink tree through
/// `Validate`, so the root and every escapee shrink candidate are valid.
/// Variant weights use `#[gen_valid(weight = N)]`, falling back to
/// `#[gen_unchecked(weight = N)]`. A container attribute
/// `#[gen_valid(from = path)]` calls `path()` instead, which is useful when a
/// cheap direct constructor exists for a sparse outer invariant.
#[proc_macro_derive(GenValid, attributes(validate, gen_unchecked, gen_valid))]
pub fn derive_gen_valid(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_gen_valid(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Resolve the path to the property crate in the *consuming* package.
///
/// Direct users get their (possibly renamed) `maxwell-prop` dependency.
/// Users who only depend on the `maxwell` facade get `::maxwell::prop`, which
/// is the facade's public re-export of the same crate.
fn prop_path() -> TokenStream2 {
    match crate_name("maxwell-prop") {
        // `maxwell-prop` declares `extern crate self as maxwell_prop`, so the
        // absolute path also works in unit tests and doctests inside the
        // property crate itself.
        Ok(FoundCrate::Itself) => quote!(::maxwell_prop),
        Ok(FoundCrate::Name(name)) => {
            let ident = format_ident!("{}", name.replace('-', "_"));
            quote!(::#ident)
        }
        Err(_) => match crate_name("maxwell") {
            Ok(FoundCrate::Itself) => quote!(crate::prop),
            Ok(FoundCrate::Name(name)) => {
                let ident = format_ident!("{}", name.replace('-', "_"));
                quote!(::#ident::prop)
            }
            Err(_) => quote!(::maxwell_prop),
        },
    }
}

#[derive(Default)]
struct ValidateAttrs {
    skip: bool,
    rename: Option<String>,
}

#[derive(Default)]
struct GenAttrs {
    weight: Option<u32>,
    from: Option<Path>,
}

fn parse_validate_attrs(attrs: &[Attribute]) -> syn::Result<ValidateAttrs> {
    let mut out = ValidateAttrs::default();
    for attr in attrs {
        if !attr.path().is_ident("validate") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip") {
                out.skip = true;
                Ok(())
            } else if meta.path.is_ident("rename") {
                let lit: LitStr = meta.value()?.parse()?;
                out.rename = Some(lit.value());
                Ok(())
            } else {
                Err(meta.error(
                    "unsupported `validate` attribute; expected `skip` or `rename = \"...\"`",
                ))
            }
        })?;
    }
    Ok(out)
}

fn parse_gen_attrs(attrs: &[Attribute], name: &str) -> syn::Result<GenAttrs> {
    let mut out = GenAttrs::default();
    for attr in attrs {
        if !attr.path().is_ident(name) {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("weight") {
                let lit: LitInt = meta.value()?.parse()?;
                out.weight = Some(lit.base10_parse()?);
                Ok(())
            } else if meta.path.is_ident("from") {
                let path: Path = meta.value()?.parse()?;
                out.from = Some(path);
                Ok(())
            } else {
                Err(meta.error(format!(
                    "unsupported `{name}` attribute; expected `weight = N` or `from = path`"
                )))
            }
        })?;
    }
    Ok(out)
}

fn parse_field_validate_attrs(fields: &Fields) -> syn::Result<Vec<ValidateAttrs>> {
    fields
        .iter()
        .map(|field| parse_validate_attrs(&field.attrs))
        .collect()
}

struct Mention<'a> {
    ident: &'a Ident,
    found: bool,
}

impl<'ast> Visit<'ast> for Mention<'_> {
    fn visit_type_path(&mut self, node: &'ast syn::TypePath) {
        if node
            .path
            .segments
            .iter()
            .any(|segment| segment.ident == *self.ident)
        {
            self.found = true;
        }
        syn::visit::visit_type_path(self, node);
    }
}

fn type_mentions(ty: &Type, ident: &Ident) -> bool {
    let mut mention = Mention {
        ident,
        found: false,
    };
    mention.visit_type(ty);
    mention.found
}

fn all_field_types(input: &DeriveInput) -> Vec<Type> {
    fn push_types(fields: &Fields, out: &mut Vec<Type>) {
        for field in fields.iter() {
            out.push(field.ty.clone());
        }
    }

    let mut out = Vec::new();
    match &input.data {
        Data::Struct(data) => push_types(&data.fields, &mut out),
        Data::Enum(data) => {
            for variant in &data.variants {
                push_types(&variant.fields, &mut out);
            }
        }
        Data::Union(_) => {}
    }
    out
}

fn validated_field_types(input: &DeriveInput) -> syn::Result<Vec<Type>> {
    let mut out = Vec::new();
    match &input.data {
        Data::Struct(data) => {
            let attrs = parse_field_validate_attrs(&data.fields)?;
            for (field, attrs) in data.fields.iter().zip(attrs) {
                if !attrs.skip {
                    out.push(field.ty.clone());
                }
            }
        }
        Data::Enum(data) => {
            for variant in &data.variants {
                let variant_attrs = parse_validate_attrs(&variant.attrs)?;
                if variant_attrs.skip {
                    continue;
                }
                let attrs = parse_field_validate_attrs(&variant.fields)?;
                for (field, attrs) in variant.fields.iter().zip(attrs) {
                    if !attrs.skip {
                        out.push(field.ty.clone());
                    }
                }
            }
        }
        Data::Union(_) => {}
    }
    Ok(out)
}

fn add_type_param_predicates(
    generics: &Generics,
    types: &[Type],
    bounds: &[Path],
    add_static: bool,
) -> Generics {
    let mut generics = generics.clone();
    let bound_tokens: Vec<TokenStream2> = bounds.iter().map(|bound| quote!(#bound)).collect();
    let mut predicates: Vec<syn::WherePredicate> = Vec::new();
    for param in generics.params.clone() {
        let GenericParam::Type(param) = param else {
            continue;
        };
        let ident = param.ident;
        if add_static {
            predicates.push(parse_quote!(#ident: 'static));
        }
        if !bounds.is_empty() && types.iter().any(|ty| type_mentions(ty, &ident)) {
            predicates.push(parse_quote!(#ident: #(#bound_tokens)+*));
        }
    }
    let where_clause = generics.make_where_clause();
    where_clause.predicates.extend(predicates);
    generics
}

fn add_where_predicate(generics: &mut Generics, predicate: syn::WherePredicate) {
    generics.make_where_clause().predicates.push(predicate);
}

fn validate_struct_body(fields: &Fields, attrs: &[ValidateAttrs]) -> TokenStream2 {
    let prop = prop_path();
    match fields {
        Fields::Unit => quote!(#prop::validity::Validation::valid()),
        Fields::Named(named) => {
            let mut stmts = Vec::new();
            for (field, attrs) in named.named.iter().zip(attrs) {
                if attrs.skip {
                    continue;
                }
                let ident = field.ident.as_ref().expect("named field has an ident");
                let name = attrs.rename.clone().unwrap_or_else(|| ident.to_string());
                let label = format!("field `{name}`");
                stmts.push(quote! {
                    validation = validation.delve(#label, &self.#ident);
                });
            }
            if stmts.is_empty() {
                return quote!(#prop::validity::Validation::valid());
            }
            quote! {
                let mut validation = #prop::validity::Validation::valid();
                #(#stmts)*
                validation
            }
        }
        Fields::Unnamed(unnamed) => {
            let mut stmts = Vec::new();
            for (position, (_, attrs)) in unnamed.unnamed.iter().zip(attrs).enumerate() {
                if attrs.skip {
                    continue;
                }
                let index = syn::Index::from(position);
                let label = match &attrs.rename {
                    Some(rename) => format!("field `{rename}`"),
                    None => format!("field at index {position}"),
                };
                stmts.push(quote! {
                    validation = validation.delve(#label, &self.#index);
                });
            }
            if stmts.is_empty() {
                return quote!(#prop::validity::Validation::valid());
            }
            quote! {
                let mut validation = #prop::validity::Validation::valid();
                #(#stmts)*
                validation
            }
        }
    }
}

fn validate_enum_body(data: &DataEnum) -> syn::Result<TokenStream2> {
    let prop = prop_path();
    if data.variants.is_empty() {
        return Ok(quote!(match *self {}));
    }
    let mut arms = Vec::new();
    for variant in &data.variants {
        let vident = &variant.ident;
        let variant_attrs = parse_validate_attrs(&variant.attrs)?;
        if variant_attrs.skip {
            let pattern = match &variant.fields {
                Fields::Unit => quote!(Self::#vident),
                Fields::Named(_) => quote!(Self::#vident { .. }),
                Fields::Unnamed(_) => quote!(Self::#vident(..)),
            };
            arms.push(quote!(#pattern => #prop::validity::Validation::valid()));
            continue;
        }
        let field_attrs = parse_field_validate_attrs(&variant.fields)?;
        let variant_name = variant_attrs
            .rename
            .clone()
            .unwrap_or_else(|| vident.to_string());
        let variant_label = format!("variant `{variant_name}`");
        match &variant.fields {
            Fields::Unit => {
                arms.push(quote!(Self::#vident => #prop::validity::Validation::valid()));
            }
            Fields::Named(named) => {
                let mut pattern_fields = Vec::new();
                let mut validations = Vec::new();
                for (field, attrs) in named.named.iter().zip(field_attrs.iter()) {
                    let ident = field.ident.as_ref().expect("named field has an ident");
                    if attrs.skip {
                        pattern_fields.push(quote!(#ident: _));
                        continue;
                    }
                    pattern_fields.push(quote!(#ident));
                    let name = attrs.rename.clone().unwrap_or_else(|| ident.to_string());
                    let label = format!("field `{name}`");
                    validations.push(quote!(.delve(#label, #ident)));
                }
                let inner = quote! {
                    #prop::validity::Validation::valid() #(#validations)*
                };
                arms.push(quote! {
                    Self::#vident { #(#pattern_fields),* } => {
                        #prop::validity::Validation::valid()
                            .delve(#variant_label, &(#inner))
                    }
                });
            }
            Fields::Unnamed(unnamed) => {
                let mut pattern_parts = Vec::new();
                let mut validations = Vec::new();
                for (index, (_, attrs)) in
                    unnamed.unnamed.iter().zip(field_attrs.iter()).enumerate()
                {
                    if attrs.skip {
                        pattern_parts.push(quote!(_));
                        continue;
                    }
                    let binding = format_ident!("__field_{index}");
                    pattern_parts.push(quote!(#binding));
                    let label = match &attrs.rename {
                        Some(rename) => format!("field `{rename}`"),
                        None => format!("field at index {index}"),
                    };
                    validations.push(quote!(.delve(#label, #binding)));
                }
                let inner = quote! {
                    #prop::validity::Validation::valid() #(#validations)*
                };
                arms.push(quote! {
                    Self::#vident(#(#pattern_parts),*) => {
                        #prop::validity::Validation::valid()
                            .delve(#variant_label, &(#inner))
                    }
                });
            }
        }
    }
    Ok(quote!(match self { #(#arms),* }))
}

fn expand_validate(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let prop = prop_path();
    let name = &input.ident;
    let body = match &input.data {
        Data::Struct(data) => {
            let attrs = parse_field_validate_attrs(&data.fields)?;
            validate_struct_body(&data.fields, &attrs)
        }
        Data::Enum(data) => validate_enum_body(data)?,
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                input,
                "`Validate` cannot be derived for unions",
            ));
        }
    };
    let validated_types = validated_field_types(input)?;
    let bounds = vec![parse_quote!(#prop::validity::Validate)];
    let generics = add_type_param_predicates(&input.generics, &validated_types, &bounds, false);
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #prop::validity::Validate for #name #ty_generics #where_clause {
            fn validate(&self) -> #prop::validity::Validation {
                #body
            }
        }
    })
}

fn right_nested_pattern(bindings: &[Ident]) -> TokenStream2 {
    if bindings.len() == 1 {
        let binding = &bindings[0];
        quote!(#binding)
    } else {
        let first = &bindings[0];
        let rest = right_nested_pattern(&bindings[1..]);
        quote!((#first, #rest))
    }
}

fn nested_tuple_gen(gens: &[TokenStream2]) -> TokenStream2 {
    let prop = prop_path();
    if gens.len() == 1 {
        gens[0].clone()
    } else {
        let first = &gens[0];
        let rest = nested_tuple_gen(&gens[1..]);
        quote!(#prop::r#gen::tuple2(#first, #rest))
    }
}

fn generate_fields(
    field_gens: Vec<TokenStream2>,
    make: impl Fn(&[Ident]) -> TokenStream2,
) -> TokenStream2 {
    let prop = prop_path();
    let count = field_gens.len();
    if count == 0 {
        let value = make(&[]);
        return quote!(#prop::Gen::constant(#value));
    }
    let bindings: Vec<Ident> = (0..count)
        .map(|index| format_ident!("__field_{index}"))
        .collect();
    let pattern = right_nested_pattern(&bindings);
    let gen_expr = nested_tuple_gen(&field_gens);
    let construct = make(&bindings);
    quote! {
        (#gen_expr).map(move |#pattern| #construct)
    }
}

fn field_gen_exprs(
    fields: &Fields,
    trait_path: &TokenStream2,
    method: &TokenStream2,
) -> Vec<TokenStream2> {
    fields
        .iter()
        .map(|field| {
            let ty = &field.ty;
            quote!(<#ty as #trait_path>::#method())
        })
        .collect()
}

fn struct_make<'a>(name: &'a Ident, fields: &'a Fields) -> impl Fn(&[Ident]) -> TokenStream2 + 'a {
    move |bindings| match fields {
        Fields::Unit => quote!(#name),
        Fields::Named(named) if named.named.is_empty() => quote!(#name {}),
        Fields::Named(named) => {
            let pairs: Vec<TokenStream2> = named
                .named
                .iter()
                .map(|field| field.ident.clone().expect("named field has an ident"))
                .zip(bindings.iter())
                .map(|(ident, binding)| quote!(#ident: ::std::clone::Clone::clone(#binding)))
                .collect();
            quote!(Self { #(#pairs),* })
        }
        Fields::Unnamed(unnamed) if unnamed.unnamed.is_empty() => quote!(#name()),
        Fields::Unnamed(_) => {
            let clones: Vec<TokenStream2> = bindings
                .iter()
                .map(|binding| quote!(::std::clone::Clone::clone(#binding)))
                .collect();
            quote!(Self( #(#clones),* ))
        }
    }
}

fn variant_make<'a>(
    name: &'a Ident,
    variant: &'a Variant,
) -> impl Fn(&[Ident]) -> TokenStream2 + 'a {
    let vident = &variant.ident;
    let fields = &variant.fields;
    move |bindings| match fields {
        Fields::Unit => quote!(#name::#vident),
        Fields::Named(named) if named.named.is_empty() => quote!(#name::#vident {}),
        Fields::Named(named) => {
            let pairs: Vec<TokenStream2> = named
                .named
                .iter()
                .map(|field| field.ident.clone().expect("named field has an ident"))
                .zip(bindings.iter())
                .map(|(ident, binding)| quote!(#ident: ::std::clone::Clone::clone(#binding)))
                .collect();
            quote!(Self::#vident { #(#pairs),* })
        }
        Fields::Unnamed(unnamed) if unnamed.unnamed.is_empty() => {
            quote!(#name::#vident())
        }
        Fields::Unnamed(_) => {
            let clones: Vec<TokenStream2> = bindings
                .iter()
                .map(|binding| quote!(::std::clone::Clone::clone(#binding)))
                .collect();
            quote!(Self::#vident( #(#clones),* ))
        }
    }
}

fn enum_gen_expr(
    name: &Ident,
    data: &DataEnum,
    trait_path: &TokenStream2,
    method: &TokenStream2,
    gen_valid_weights: bool,
) -> syn::Result<TokenStream2> {
    let prop = prop_path();
    if data.variants.is_empty() {
        return Ok(quote!(#prop::Gen::<Self>::choice(
            ::std::vec::Vec::new()
        )));
    }
    let mut variant_gens = Vec::new();
    let mut weights = Vec::new();
    let mut any_weight = false;
    for variant in &data.variants {
        let gens = field_gen_exprs(&variant.fields, trait_path, method);
        let make = variant_make(name, variant);
        variant_gens.push(generate_fields(gens, make));
        let mut weight = None;
        if gen_valid_weights {
            weight = parse_gen_attrs(&variant.attrs, "gen_valid")?.weight;
        }
        if weight.is_none() {
            weight = parse_gen_attrs(&variant.attrs, "gen_unchecked")?.weight;
        }
        if weight.is_some() {
            any_weight = true;
        }
        weights.push(weight.unwrap_or(1));
    }
    if any_weight {
        let weighted: Vec<TokenStream2> = weights
            .iter()
            .zip(variant_gens.iter())
            .map(|(weight, generator)| quote!((#weight, #generator)))
            .collect();
        Ok(quote!(#prop::Gen::frequency(
            ::std::vec![#(#weighted),*]
        )))
    } else {
        Ok(quote!(#prop::Gen::choice(
            ::std::vec![#(#variant_gens),*]
        )))
    }
}

fn expand_gen_unchecked(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let prop = prop_path();
    let name = &input.ident;
    let attrs = parse_gen_attrs(&input.attrs, "gen_unchecked")?;
    let body = if let Some(path) = &attrs.from {
        quote!(#path())
    } else {
        match &input.data {
            Data::Struct(data) => {
                let gens = field_gen_exprs(
                    &data.fields,
                    &quote!(#prop::validity::GenUnchecked),
                    &quote!(gen_unchecked),
                );
                let make = struct_make(name, &data.fields);
                generate_fields(gens, make)
            }
            Data::Enum(data) => enum_gen_expr(
                name,
                data,
                &quote!(#prop::validity::GenUnchecked),
                &quote!(gen_unchecked),
                false,
            )?,
            Data::Union(_) => {
                return Err(syn::Error::new_spanned(
                    input,
                    "`GenUnchecked` cannot be derived for unions",
                ));
            }
        }
    };
    let field_types = all_field_types(input);
    let bounds = if attrs.from.is_some() {
        Vec::new()
    } else {
        vec![
            parse_quote!(#prop::validity::GenUnchecked),
            parse_quote!(::std::clone::Clone),
        ]
    };
    let generics = add_type_param_predicates(&input.generics, &field_types, &bounds, true);
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #prop::validity::GenUnchecked for #name #ty_generics #where_clause {
            fn gen_unchecked() -> #prop::Gen<Self> {
                #body
            }
        }
    })
}

fn expand_gen_valid(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let prop = prop_path();
    let name = &input.ident;
    let attrs = parse_gen_attrs(&input.attrs, "gen_valid")?;
    let custom = attrs.from.is_some();
    let body = if let Some(path) = &attrs.from {
        quote!(#path())
    } else {
        let structural = match &input.data {
            Data::Struct(data) => {
                let gens = field_gen_exprs(
                    &data.fields,
                    &quote!(#prop::validity::GenValid),
                    &quote!(gen_valid),
                );
                let make = struct_make(name, &data.fields);
                generate_fields(gens, make)
            }
            Data::Enum(data) => enum_gen_expr(
                name,
                data,
                &quote!(#prop::validity::GenValid),
                &quote!(gen_valid),
                true,
            )?,
            Data::Union(_) => {
                return Err(syn::Error::new_spanned(
                    input,
                    "`GenValid` cannot be derived for unions",
                ));
            }
        };
        quote!(#prop::validity::gen_valid_from(#structural))
    };
    let field_types = all_field_types(input);
    let bounds = if custom {
        Vec::new()
    } else {
        vec![
            parse_quote!(#prop::validity::GenValid),
            parse_quote!(::std::clone::Clone),
        ]
    };
    let mut generics = add_type_param_predicates(&input.generics, &field_types, &bounds, true);
    if !custom {
        add_where_predicate(
            &mut generics,
            parse_quote!(Self: #prop::validity::Validate),
        );
    }
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();
    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #prop::validity::GenValid for #name #ty_generics #where_clause {
            fn gen_valid() -> #prop::Gen<Self> {
                #body
            }
        }
    })
}
