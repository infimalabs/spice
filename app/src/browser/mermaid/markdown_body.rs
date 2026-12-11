//! Mount parser-owned Markdown slots without creating per-slot event roots.

use std::collections::HashMap;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, Node};
use yew::prelude::*;
use yew::virtual_dom::{ApplyAttributeAs, VTag};

use super::{MathImage, MermaidImage};
use crate::browser::{clock, watchband};
use crate::speech_queue::SpeechControl;

#[derive(Clone, PartialEq)]
pub(in crate::browser) struct MarkdownControl {
    pub(in crate::browser) target: AttrValue,
    pub(in crate::browser) content: Html,
}

#[derive(Properties, PartialEq)]
pub(in crate::browser) struct MarkdownBodyProps {
    pub(in crate::browser) html: AttrValue,
    pub(in crate::browser) sources: Rc<Vec<AttrValue>>,
    pub(in crate::browser) final_answer: bool,
    pub(in crate::browser) quote_tasks: Rc<crate::runtime::QuoteTasks>,
    #[prop_or_default]
    pub(in crate::browser) controls: Rc<Vec<MarkdownControl>>,
    /// The card's attribution, mounted in every hunk it owns.
    #[prop_or_default]
    pub(in crate::browser) signoff: Option<Html>,
    /// Controls for non-prose cards, outside all nested quote blocks.
    #[prop_or_default]
    pub(in crate::browser) corner: Option<Html>,
    /// Mount one authored line as phrasing content rather than a body block.
    #[prop_or_default]
    pub(in crate::browser) inline: bool,
}

const SLOTS: &str = "[data-mermaid-slot], .math.math-inline, .math.math-display, \
    .message-quote-age-slot[data-quote-age-authored], .message-quote-task-tail[data-quote-tasks], \
    .message-signoff-slot[data-signoff-slot], .message-controls-slot[data-message-controls]";

#[derive(Default)]
struct Markup {
    nodes: Vec<MarkupNode>,
    control_depths: Vec<(NodeRef, usize)>,
}

enum MarkupNode {
    Static(Node),
    Dynamic(Box<DynamicNode>),
}

struct DynamicNode {
    tag: VTag,
    children: Children,
}

enum Children {
    Markup(Vec<MarkupNode>),
    Diagram(usize),
    Math {
        source: AttrValue,
        display: bool,
    },
    QuoteAge {
        authored: i64,
        href: Option<AttrValue>,
    },
    QuoteTasks(String),
    Signoff,
    Controls {
        target: String,
        occurrence: usize,
    },
}

impl Markup {
    fn parse(html: &str) -> Self {
        let document = web_sys::window().unwrap().document().unwrap();
        let root = document.create_element("div").unwrap();
        // `html` is the shared Markdown renderer's sanitized output. Use the
        // same fragment parser as Yew's VRaw, preserving text and raw subtrees.
        root.set_inner_html(html);
        let mut markup = Self::default();
        markup.nodes = markup.parse_children(&root, &mut HashMap::new());
        markup
    }

    fn parse_children(
        &mut self,
        element: &Element,
        occurrences: &mut HashMap<String, usize>,
    ) -> Vec<MarkupNode> {
        let mut children = Vec::new();
        while let Some(node) = element.first_child() {
            element.remove_child(&node).unwrap();
            children.push(self.parse_node(node, occurrences));
        }
        children
    }

    fn parse_node(&mut self, node: Node, occurrences: &mut HashMap<String, usize>) -> MarkupNode {
        let Some(element) = node.dyn_ref::<Element>() else {
            return MarkupNode::Static(node);
        };
        let slot = element
            .matches(SLOTS)
            .unwrap()
            .then(|| slot_contents(element, occurrences))
            .flatten();
        if slot.is_none() && element.query_selector(SLOTS).unwrap().is_none() {
            return MarkupNode::Static(node);
        }

        // Only slot-bearing paths need VTags. Static subtrees keep their DOM
        // identity even when board updates add or change a quote's task badges.
        let mut tag = VTag::new(element.local_name());
        let names = element.get_attribute_names();
        let attributes = tag.attributes.get_mut_index_map();
        for name in names.iter().filter_map(|name| name.as_string()) {
            if let Some(value) = element.get_attribute(&name) {
                attributes.insert(name.into(), (value.into(), ApplyAttributeAs::Attribute));
            }
        }
        if matches!(slot, Some(Children::Controls { .. })) {
            let depth = element
                .get_attribute("data-message-quote-depth")
                .and_then(|depth| depth.parse().ok())
                .unwrap_or(0);
            self.control_depths.push((tag.node_ref.clone(), depth));
        }
        let children =
            slot.unwrap_or_else(|| Children::Markup(self.parse_children(element, occurrences)));
        MarkupNode::Dynamic(Box::new(DynamicNode { tag, children }))
    }

    fn apply_control_depths(&self) {
        for (node, depth) in &self.control_depths {
            if let Some(element) = node.cast::<HtmlElement>() {
                // The app CSP refuses raw inline styles. Depth is producer-owned.
                element
                    .style()
                    .set_property("--message-quote-depth", &depth.to_string())
                    .unwrap();
            }
        }
    }
}

fn slot_contents(element: &Element, occurrences: &mut HashMap<String, usize>) -> Option<Children> {
    if let Some(index) = element.get_attribute("data-mermaid-slot") {
        return index.parse().ok().map(Children::Diagram);
    }
    if element
        .matches(".math.math-inline, .math.math-display")
        .unwrap()
    {
        return element
            .text_content()
            .filter(|source| !source.is_empty())
            .map(|source| Children::Math {
                source: source.into(),
                display: element.matches(".math-display").unwrap(),
            });
    }
    if let Some(authored) = element.get_attribute("data-quote-age-authored") {
        let href = element
            .get_attribute("data-quote-source")
            .filter(|source| !source.is_empty())
            .map(|source| crate::view::quote_source_href(&source).into());
        return authored
            .parse()
            .ok()
            .map(|authored| Children::QuoteAge { authored, href });
    }
    if let Some(steering) = element.get_attribute("data-quote-tasks") {
        return Some(Children::QuoteTasks(steering));
    }
    if element.has_attribute("data-signoff-slot") {
        return Some(Children::Signoff);
    }
    let target = element.get_attribute("data-message-controls")?;
    let occurrence = occurrences.entry(target.clone()).or_default();
    let slot = Children::Controls {
        target,
        occurrence: *occurrence,
    };
    *occurrence += 1;
    Some(slot)
}

impl MarkupNode {
    fn render(&self, props: &MarkdownBodyProps) -> Html {
        match self {
            Self::Static(node) => Html::VRef(node.clone()),
            Self::Dynamic(node) => {
                let mut tag = node.tag.clone();
                if let Children::Markup(children) = &node.children {
                    tag.add_children(children.iter().map(|child| child.render(props)));
                } else {
                    tag.add_child(node.children.render_slot(props));
                }
                tag.into()
            }
        }
    }
}

impl Children {
    fn render_slot(&self, props: &MarkdownBodyProps) -> Html {
        match self {
            Self::Markup(_) => unreachable!(),
            Self::Diagram(index) => props.sources.get(*index).map_or_else(Html::default, |source| {
                html! { <MermaidImage source={source.clone()} final_answer={props.final_answer} /> }
            }),
            Self::Math { source, display } => html! { <MathImage source={source.clone()} display={*display} /> },
            Self::QuoteAge { authored, href } => html! {
                <clock::Age authored={*authored} class={classes!("relative-age", "message-quote-age")}
                    href={href.clone()} label="Link to quoted source" />
            },
            Self::QuoteTasks(steering) => props.quote_tasks.get(steering).map_or_else(Html::default, |handles| {
                html! { {for handles.iter().map(quote_task_chip)} }
            }),
            Self::Signoff => props.signoff.as_ref().map_or_else(Html::default, |signoff| {
                html! { <span class="message-signoff">{signoff.clone()}</span> }
            }),
            Self::Controls { target, occurrence } => props.controls.iter().enumerate()
                .find(|(_, control)| control.target.as_str() == target).map_or_else(Html::default, |(index, control)| {
                    let context = SpeechControl::new(index, *occurrence);
                    html! {
                        <ContextProvider<SpeechControl> {context}>
                            <span>{control.content.clone()}</span>
                        </ContextProvider<SpeechControl>>
                    }
                }),
        }
    }
}

fn quote_task_chip(handle: &wire::TaskHandle) -> Html {
    let label = format!("Open task {}", handle.as_str());
    let handle = handle.as_str().to_owned();
    html! {
        <span class="message-task-chip" role="button" tabindex="0" data-task-handle={handle.clone()}
              aria-label={label.clone()} title={label}>
            <span class="message-task-chip-label">{handle}</span>
        </span>
    }
}

#[function_component(MarkdownBody)]
pub(in crate::browser) fn markdown_body(props: &MarkdownBodyProps) -> Html {
    let host = use_node_ref();
    watchband::use_markdown_image_resolution_events(host.clone(), props.html.clone());
    let template_key = (props.html.clone(), props.inline);
    let markup = use_memo(template_key.clone(), |(html, _)| {
        Markup::parse(html.as_str())
    });
    {
        let markup = markup.clone();
        use_effect_with(template_key, move |_| markup.apply_control_depths());
    }
    let content = html! {
        <>
            {props.corner.clone().unwrap_or_default()}
            {for markup.nodes.iter().map(|node| node.render(props))}
        </>
    };
    if props.inline {
        html! { <span ref={host} class="markdown-body markdown-line">{content}</span> }
    } else {
        html! {
            <div ref={host} class="message-body markdown-body"
                onclick={Callback::from(|event: MouseEvent| crate::browser::card_target::remember_quote_return(&event))}>
                {content}
            </div>
        }
    }
}
