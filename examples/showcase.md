# Markdown 功能演示 Feature Showcase

[TOC]

## 行内格式

普通文本、**加粗 bold**、*强调 emphasis*、***两者 both***、~~删除线~~、`inline code`、H<sub>2</sub>O、x<sup>2</sup>、<u>下划线</u>、<mark>标记</mark>、<kbd>Ctrl</kbd>+<kbd>C</kbd>。

中文标点紧邻强调符号：**注意：**请先备份。这是**“引号”**的例子，还有~~删除。~~后面的文字。英文 don't 与 “quoted text” 的引号应为西文字形。

自动链接 https://example.com/path_with_underscores?a=1&b=2，以及邮箱 <me@example.com>；[行内链接](https://www.rust-lang.org "Rust 官网")、[引用链接][rust]、[文内链接](#表格)。泛型 Vec<String> 不应丢失。

单个换行
在中文之间不产生空格，
but between English
words it becomes a space.

这一行以两个空格结尾  
于是在此强制换行。

[rust]: https://www.rust-lang.org

## 列表

- 第一层
  - 第二层
    - 第三层

      第三层的第二段落，与列表文字对齐。
- 含代码的条目：

  ```sh
  cargo build --release   # 编译
  ```

- 含引用的条目

  > 引用内容

3. 从三开始
4. 继续
   1. 嵌套有序
   2. 第二项

- [x] 已完成的任务
- [ ] 未完成的任务，文字较长时应当换行并与上一行的文字对齐，而不是与复选框对齐，这样阅读起来更加清晰整齐
  - [ ] 子任务

## 引用与提示

> 第一层引用，包含 **加粗**、*强调* 与 `code`。
>
> > 第二层引用。
>
> - 引用中的列表

> [!NOTE]
> 这是一条提示信息。

> [!WARNING]
> 操作不可撤销，请先备份数据。

## 表格

| 左对齐 | 居中 | 右对齐 |
|:-------|:----:|-------:|
| 单元格 | `code` | 1,024 |
| 含<br>换行 | **粗体** | 3.14 |
| 转义 \| 竖线 | $x^2$ | [链接](https://example.com) |

<table>
  <tr><th rowspan="2">方法</th><th colspan="2">准确率</th></tr>
  <tr><th>验证集</th><th>测试集</th></tr>
  <tr><td>A</td><td>0.91</td><td>0.89</td></tr>
  <tr><td>B</td><td colspan="2">未收敛</td></tr>
</table>

| 字段 | 类型 | 说明 |
|---|---|---|
| `id` | `u64` | 全局唯一标识符，由服务端生成，客户端不应假设其连续或单调递增 |
| `created_at` | `Timestamp` | 创建时间，ISO 8601 格式，例如 `2026-12-25T08:00:00Z` |
| `extra_metadata_map` | `HashMap<String, Value>` | 可选字段。键名区分大小写；值可以是字符串、数字、布尔或嵌套对象，单条记录总大小不得超过 64 KiB |

## 图片

![按原始尺寸显示的截图](images/screenshot.png)

<img src="images/photo.jpg" alt="缩放到 40% 的照片" style="zoom:40%;" />

<div align="center"><img src="images/pattern.webp" width="160"><br>居中的 WebP 图片</div>

行内图标 <img src="images/icon.png" width="14"> 与文字同行。

## 代码

```rust
/// 计算斐波那契数列
pub fn fib(n: u32) -> u64 {
    match n {
        0 | 1 => u64::from(n), // base case
        _ => fib(n - 1) + fib(n - 2),
    }
}
```

```json
{"name": "mdpack", "很长的一行": "this line is deliberately long so that it has to wrap inside the code box without running off the page"}
```

    缩进代码块
    	with a tab

---

## 其他

同一脚注可以多次引用[^a]，第二次引用指向同一编号[^a]。脚注可以包含 `code`、公式与多个段落[^b]。

<details>
<summary>折叠内容</summary>

折叠块内的 **Markdown** 会完整保留。

</details>

[^a]: 第一条脚注。
[^b]: 第二条脚注，含公式 $a^2+b^2=c^2$。

    脚注的第二段，附[链接](https://example.com)。
