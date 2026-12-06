# Mermaid in Rex

Paragraphs stay **ordinary text** with *styles*, `code` and [links](https://mermaid.js.org), so they can be selected and copied as usual.

## A diagram

```mermaid
graph LR
  MD[Markdown] --> P{Block type}
  P -->|H1, H2| H[Heading image]
  P -->|mermaid| M[merman PNG]
  P -->|other| T[Styled text]
  H --> K[Kitty graphics]
  M --> K
```

## Lists and code

1. Read the file
   - nested item
   - [x] finished task
2. Lay it out

```go
func main() {
	fmt.Println("hello")
}
```

### A smaller heading

> Quoted text wraps inside its bar, even when it is long enough to need more than one line.

| Object | Rendered as | Rows |
|:-------|:-----------:|-----:|
| H1     | image       | 3    |
| H2     | image       | 2    |
| Table  | text        | any  |

---

## A heading long enough that it has to wrap in a narrow terminal pane

日本語 text and emoji 🎉 stay in cells.

## Images

A standalone image is drawn from the file, scaled to the pane:

![gradient test picture](assets/gradient.png)

Inline images such as ![icon](assets/gradient.png) stay as text, and so do remote ones:

![remote](https://example.com/logo.png)

![missing](assets/nope.png)
