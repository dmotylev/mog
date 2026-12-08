# Cat got your Markdown?

This is **mog**, a pager with no pedigree and *nine lives*. It shows
headings and diagrams as pictures, keeps everything else as text you can
select, and only knocks `things` off the table when [provoked](https://en.wikipedia.org/wiki/Cat).

## How a cat reads a document

```mermaid
graph LR
  D[Your Markdown] --> C{Is it interesting?}
  C -->|a heading| H[Stare at it, big]
  C -->|a diagram| P[Paw at the boxes]
  C -->|anything else| S[Sit on the text]
  H --> N[Nap on the keyboard]
  P --> N
  S -.->|eventually| N
```

## Today's plan

1. Wake up at 4 a.m.
   - [x] Demand breakfast
   - [/] Supervise the human's coffee
   - [ ] Chase the red dot
   - [-] Respect the closed door
   - [>] Knock over the plant, moved to tomorrow
   - [!] Hairball, beware
   - [?] What is behind the fridge
2. Sleep for the remaining 16 hours

## Code in colour

Even cats write Rust. Code blocks take your terminal's palette, for any
language bat knows.

```rust
#[derive(Debug, PartialEq)]
enum Mood { Purring, Plotting, Asleep }

fn mood(hour: u8, fed: bool) -> Mood {
    match (hour, fed) {
        (4, false) => Mood::Plotting, // the breakfast campaign begins
        (_, true) => Mood::Purring,
        _ => Mood::Asleep,
    }
}
```

### The fine print

> If a cat sits on your keyboard, the resulting document is now theirs,
> and so is the chair, the warm spot, and anything left on the table.

| Spot | Warmth | Naps per day |
|:-----|:------:|-------------:|
| Keyboard | toasty | 3 |
| Sunbeam | glorious | 7 |
| Your clean laundry | perfect | 11 |

| Habit | When<br>(local time) | What it means for you |
|:------|:--------------------:|:----------------------|
| The zoomies | 05:00 | You are awake now. There is no snooze button, and the hallway is a racetrack until further notice. |
| Knocking things off the table | Whenever you look | Gravity is being tested, again. Your favourite mug is next, and it knows. |
| Sitting on the keyboard | During calls | Your meeting has a guest speaker.<br>They have opinions about the agenda. |
| The slow blink | Evenings | You are trusted. Blink back. |

---

## A heading so long it has to curl up and wrap in a narrow terminal pane

猫は液体です. Cats are liquid 🐈, and so is text that keeps to its cells.

## Pictures

A picture alone in its paragraph is drawn from the file, scaled to the pane:

![a gradient, the colour of a ginger cat at sunset](assets/gradient.png)

Pictures in the middle of a sentence, like this ![tiny](assets/gradient.png) one,
are drawn a line high, as a cat curls up to fit the box. Ones on the
internet are fetched, in the background, like a cat bringing in something
from the garden:

![the same gradient, fetched from GitHub](https://raw.githubusercontent.com/dmotylev/mog/main/assets/gradient.png)

![the cat ate this picture](assets/nope.png)
