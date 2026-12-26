//! `#[derive(Snap)]`: every field of a struct, or a variant's index then its fields, in
//! declaration order (`fnv_snap::Snap`). No field is skipped and serde's attributes are
//! ignored: the snapshot holds what the program holds.
//!
//! `#[snap(new)]` on a field: snapshots from before it are read with its `Default` there;
//! `#[snap(new = <expression>)]`: with that value (`fnv_snap::shape`).

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Ts};
use quote::quote;
use syn::{parse_macro_input, Data, DeriveInput, Fields, GenericParam, Ident, Index};

#[proc_macro_derive(Snap, attributes(snap))]
pub fn derive_snap(input: TokenStream) -> TokenStream {
    let mut ast = parse_macro_input!(input as DeriveInput);
    for p in ast.generics.params.iter_mut() {
        if let GenericParam::Type(t) = p {
            t.bounds.push(syn::parse_quote!(::fnv_snap::Snap));
        }
    }
    let name = &ast.ident;
    let (imp, ty, wh) = ast.generics.split_for_impl();
    let (put, get, kind) = match &ast.data {
        Data::Struct(s) => {
            let (put, build) = fields(&s.fields, true);
            let shape = shapes(&s.fields);
            (put, quote! { Ok(#name #build) }, quote! { ::fnv_snap::Kind::Struct(#shape) })
        }
        Data::Enum(e) => {
            let mut puts = Vec::new();
            let mut gets = Vec::new();
            let mut kinds = Vec::new();
            for (k, v) in e.variants.iter().enumerate() {
                let vn = &v.ident;
                let k = k as u64;
                let (pat, put_fields) = pattern(&v.fields);
                puts.push(quote! { #name::#vn #pat => { ::fnv_snap::put_len(w, #k as usize); #put_fields } });
                let (_, build) = fields(&v.fields, false);
                gets.push(quote! { #k => Ok(#name::#vn #build), });
                let shape = shapes(&v.fields);
                kinds.push(quote! { (stringify!(#vn).to_string(), #shape) });
            }
            (
                quote! { match self { #(#puts)* } },
                quote! {
                    match ::fnv_snap::get_len(r)? as u64 {
                        #(#gets)*
                        v => Err(::fnv_snap::Error::new(format!("{}: no variant {v}", stringify!(#name)))),
                    }
                },
                quote! { ::fnv_snap::Kind::Enum(vec![#(#kinds),*]) },
            )
        }
        Data::Union(_) => panic!("Snap: unions are not supported"),
    };
    quote! {
        impl #imp ::fnv_snap::Snap for #name #ty #wh {
            #[allow(unused_variables)]
            fn put(&self, w: &mut Vec<u8>) { #put }
            #[allow(unused_variables)]
            fn get(r: &mut ::fnv_snap::Reader) -> Result<Self, ::fnv_snap::Error> { #get }
            #[allow(unused_variables)]
            fn shape(s: &mut ::fnv_snap::Shapes) -> ::fnv_snap::Shape { s.named::<Self>(|s| #kind) }
        }
    }
    .into()
}

/// The fields as `fnv_snap::shape::Field`s.
fn shapes(f: &Fields) -> Ts {
    let all = f.iter().enumerate().map(|(k, x)| {
        let name = x.ident.as_ref().map_or_else(|| k.to_string(), |n| n.to_string());
        let name = name.trim_start_matches("r#");
        let ty = &x.ty;
        let mut new = quote! { None };
        for a in x.attrs.iter().filter(|a| a.path().is_ident("snap")) {
            let read = a.parse_nested_meta(|m| {
                if !m.path.is_ident("new") {
                    return Err(m.error("snap: only `new` is known"));
                }
                let value = if m.input.peek(syn::Token![=]) {
                    let e: syn::Expr = m.value()?.parse()?;
                    quote! { #e }
                } else {
                    quote! { ::core::default::Default::default() }
                };
                new = quote! { Some({ let v: #ty = #value; ::fnv_snap::to_vec(&v) }) };
                Ok(())
            });
            if let Err(e) = read {
                new = e.to_compile_error();
            }
        }
        quote! { ::fnv_snap::shape::Field { name: #name.to_string(), shape: <#ty as ::fnv_snap::Snap>::shape(s), new: #new } }
    });
    quote! { vec![#(#all),*] }
}

/// A struct's field writes (from `self`) and its construction from reads.
fn fields(f: &Fields, from_self: bool) -> (Ts, Ts) {
    match f {
        Fields::Named(n) => {
            let names: Vec<&Ident> = n.named.iter().map(|x| x.ident.as_ref().unwrap()).collect();
            let put = if from_self { quote! { #( ::fnv_snap::Snap::put(&self.#names, w); )* } } else { quote! {} };
            (put, quote! { { #( #names: ::fnv_snap::Snap::get(r)?, )* } })
        }
        Fields::Unnamed(u) => {
            let idx: Vec<Index> = (0..u.unnamed.len()).map(Index::from).collect();
            let gets = idx.iter().map(|_| quote! { ::fnv_snap::Snap::get(r)? });
            let put = if from_self { quote! { #( ::fnv_snap::Snap::put(&self.#idx, w); )* } } else { quote! {} };
            (put, quote! { ( #(#gets),* ) })
        }
        Fields::Unit => (quote! {}, quote! {}),
    }
}

/// A variant's binding pattern and the writes of its bindings.
fn pattern(f: &Fields) -> (Ts, Ts) {
    match f {
        Fields::Named(n) => {
            let names: Vec<&Ident> = n.named.iter().map(|x| x.ident.as_ref().unwrap()).collect();
            (quote! { { #(#names),* } }, quote! { #( ::fnv_snap::Snap::put(#names, w); )* })
        }
        Fields::Unnamed(u) => {
            let names: Vec<Ident> = (0..u.unnamed.len()).map(|k| Ident::new(&format!("f{k}"), Span::call_site())).collect();
            (quote! { ( #(#names),* ) }, quote! { #( ::fnv_snap::Snap::put(#names, w); )* })
        }
        Fields::Unit => (quote! {}, quote! {}),
    }
}
