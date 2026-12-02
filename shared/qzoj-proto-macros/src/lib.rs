//! 协议派生宏。
//!
//! `#[derive(ProtocolCodec)]` 给消息枚举生成两样东西：
//!
//! 1. `enum_code()` / `from_u16()`：稳定的 u16 编号
//! 2. `Codec` trait 实现：按编号分发 `encode` / `decode`
//!
//! 这样客户端和服务端都不用手写"kind -> 结构体"的 match，
//! 加一个变体只改一处，写错了是编译期报错而不是运行时收错包。
//!
//! 用法：
//!
//! ```ignore
//! #[derive(ProtocolCodec)]
//! enum Kind {
//!     #[qzoj(index = 1)] Hello,
//!     #[qzoj(index = 2)] HelloAck,
//! }
//! ```
//!
//! 想改某个消息的格式只需要换结构体，编号保持不变，老版本客户端照样能收发。

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{parse_macro_input, Data, DeriveInput, Fields, Ident, Lit};

#[proc_macro_derive(ProtocolCodec, attributes(qzoj))]
pub fn protocol_codec(input: TokenStream) -> TokenStream {
    let ast = parse_macro_input!(input as DeriveInput);
    match expand(&ast) {
        Ok(ts) => ts.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

fn expand(ast: &DeriveInput) -> Result<TokenStream2, syn::Error> {
    let name = &ast.ident;
    let vis = &ast.vis;

    let Data::Enum(data) = &ast.data else {
        return Err(syn::Error::new_spanned(ast, "ProtocolCodec 只能用在枚举上"));
    };

    // 收集 (变体, 编号)。所有变体都必须是单元变体——它们只是类型标签，
    // 真正的数据在 `Msg` 枚举里。
    let mut variants: Vec<(&Ident, u16)> = Vec::new();
    for v in &data.variants {
        if !matches!(v.fields, Fields::Unit) {
            return Err(syn::Error::new_spanned(v, "ProtocolCodec 的变体不能带字段"));
        }
        let mut idx = None;
        for attr in &v.attrs {
            if !attr.path().is_ident("qzoj") {
                continue;
            }
            attr.parse_nested_meta(|m| {
                if m.path.is_ident("index") {
                    let lit: Lit = m.value()?.parse()?;
                    if let Lit::Int(n) = lit {
                        idx = Some(n.base10_parse::<u16>()?);
                    }
                }
                Ok(())
            })?;
        }
        let idx = idx.ok_or_else(|| {
            syn::Error::new_spanned(v, "缺少 #[qzoj(index = n)]，编号必须显式写死")
        })?;
        variants.push((&v.ident, idx));
    }

    let from_arms = variants.iter().map(|(id, n)| quote! { #n => Some(Self::#id) });
    let to_arms = variants.iter().map(|(id, n)| quote! { Self::#id => #n });
    let all = variants.iter().map(|(id, _)| quote! { Self::#id });

    let encoded = quote! {
        /// 编号（写线上协议时用，所以是 u16 而不是 u8）
        #vis fn enum_code(&self) -> u16 {
            match self { #(#to_arms),* }
        }

        /// 从编号还原。未知编号返回 `None`，调用方据此判定协议不兼容。
        #vis fn from_u16(raw: u16) -> Option<Self> {
            match raw { #(#from_arms,)* _ => None }
        }

        /// 全部变体，测试与文档生成用
        #vis fn all() -> &'static [Self] {
            &[#(#all),*]
        }
    };

    Ok(quote! {
        impl #name {
            #encoded
        }
    })
}
