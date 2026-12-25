//! `cargo bench`: throughput on synthetic documents, no benchmark framework needed.
//!
//! `cargo bench -- 50` uses 50 MB inputs instead of 8 MB.

use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

use mdpack::{config::Config, diag::Diagnostics, docx, markdown};

const PROSE: &str = "## 方法 Methods\n\n本文提出一种基于 **Transformer** 的方法，在 *ImageNet* 上取得了 `92.3%` 的准确率[^n]，\
参见 [相关工作](https://example.com/a?b=1)。“引号”与 don't 混排，公式 $E = mc^2$ 与 $\\sum_{i=1}^n x_i$ 同行出现。\n\n\
The quick brown fox jumps over the lazy dog, and the results are consistent with earlier work.\n\n";
const TABLE: &str = "| 模型 | 参数量 | Top-1 |\n|:--|--:|:-:|\n| ResNet-50 | 25.6M | 76.1 |\n| ViT-B/16 | 86.6M | 81.8 |\n| 本文方法 | 22.0M | **83.4** |\n\n";
const LIST: &str = "1. 第一步：收集数据\n   - 清洗 raw data\n   - 去重\n2. 第二步 train the model\n\n- [x] done\n- [ ] open\n\n";
const CODE: &str = "```rust\nfn main() {\n    let xs: Vec<u32> = (0..10).collect(); // 注释\n    println!(\"{xs:?}\");\n}\n```\n\n";
const MATH: &str = "$$\n\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}\n$$\n\n";

fn main() {
    let megabytes = std::env::args().filter_map(|a| a.parse::<usize>().ok()).next().unwrap_or(8);
    let mixed = [PROSE, TABLE, LIST, CODE, PROSE, MATH].concat();
    println!("{:<12} {:>8} {:>12} {:>12} {:>12}", "input", "MB", "scan MB/s", "docx MB/s", "docx size MB");
    for (name, unit) in [
        ("mixed", mixed.as_str()),
        ("prose", PROSE),
        ("tables", TABLE),
        ("lists", LIST),
        ("code", CODE),
        ("math", MATH),
    ] {
        let mut text = String::from("# 性能测试\n\n[^n]: 脚注 footnote\n\n");
        while text.len() < megabytes * 1_000_000 {
            text.push_str(unit);
        }
        let mb = text.len() as f64 / 1e6;
        let scan = time(|| markdown::scan::scan(&text).len());
        let mut size = 0;
        let docx = time(|| {
            let mut diag = Diagnostics::default();
            size = docx::convert_to_vec(&text, Path::new("."), Config::default(), &mut diag).unwrap().len();
            size
        });
        println!("{name:<12} {mb:>8.1} {:>12.1} {:>12.1} {:>12.1}", mb / scan, mb / docx, size as f64 / 1e6);
    }
}

/// Best of three runs, in seconds.
fn time(mut f: impl FnMut() -> usize) -> f64 {
    (0..3)
        .map(|_| {
            let start = Instant::now();
            black_box(f());
            start.elapsed().as_secs_f64()
        })
        .fold(f64::INFINITY, f64::min)
}
