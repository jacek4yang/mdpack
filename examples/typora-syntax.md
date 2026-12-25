# Typora 语法总览

本文档逐项列出 Typora 支持的语法与可选扩展，每一项都附有简短说明，便于对照检查。

[toc]

## 1 块级元素

### 1.1 段落与换行

普通段落由空行分隔。
源文件中的单个换行在中文之间不产生空格，
between English words
it becomes a space.

行末两个空格  
产生换行，行末反斜杠\
同样换行，HTML 标签<br/>也是如此。

### 1.2 标题

#### 四级标题 Level 4

##### 五级标题 Level 5

###### 六级标题 Level 6

Setext 二级标题
---------------

### 1.3 引用

> 第一层引用。
> 同一段的第二行。
>
> > 第二层引用，含 **加粗** 与 `code`。
>
> 1. 引用中的有序列表
> 2. 第二项
>
> ```text
> 引用中的代码块
> ```

### 1.4 提示块

> [!NOTE]
> 说明：补充信息。

> [!TIP]
> 技巧：更好的做法。

> [!IMPORTANT]
> 重要：必须了解的内容。

> [!WARNING]
> 警告：需要立即注意。

> [!CAUTION]
> 小心：可能造成的后果。

### 1.5 列表

* 星号列表
+ 加号列表
- 减号列表
  - 二级
    1. 混合有序
    2. 第二项
       - 四级

         四级条目的第二段。

7. 从七开始
8. 继续编号

- [ ] 未完成任务
- [x] 已完成任务
  - [ ] 嵌套任务

### 1.6 代码块

```js
// 注释 comment
const sum = (a, b) => a + b;
console.log(`结果: ${sum(1, 2)}`);
```

~~~
波浪线围栏，没有语言
~~~

```
	制表符缩进
        八个空格缩进

空行之后
```

### 1.7 表格

| 左对齐 | 居中 | 右对齐 | 默认 |
| :-- | :-: | --: | --- |
| 文本 | `a \| b` | 3.14 | **粗** |
| 换<br>行 | $x_i$ | ==标记== | :smile: |
| 空单元格 | | | 末列 |

无外边框的表格：

名称 | 数值
--- | ---
甲 | 1
乙 | 2

### 1.8 分隔线

上文

***

下文

### 1.9 脚注

数字脚注[^1]、命名脚注[^note]，以及再次引用同一脚注[^1]。

[^1]: 第一条脚注。
[^note]: 命名脚注，含 **加粗**、`code` 与 $E=mc^2$。

    脚注的第二段。

## 2 行内元素

### 2.1 强调

*斜体 italic*、_下划线斜体_、**加粗 bold**、__双下划线加粗__、***粗斜体***、~~删除线~~、<u>下划线</u>。

单词内的 snake_case_name 不受影响；转义 \*星号\* 与 \_下划线\_ 原样显示。

标点紧邻：**注意：**后文；前文**“引号”**后文；*强调。*后文；~~删除。~~后文。

### 2.2 可选扩展

高亮 ==标记的文字== 与 ==marked *with emphasis*==；中文==紧邻==文字。

上标 x^2^、10^-3^、第 1^st^ 名；下标 H~2~O、CO~2~、X~long\ text~。

两种波浪线 ~~删除~~ 与 a~i~ 在同一行。单独的 ~ 与 ^ 以及 2^10 = 1024 不变。比较运算 a == b 与 c == d 不变。

表情 :smile: :rocket: :+1: :warning:，直接输入 🎉 ✅，未知名称 :not_an_emoji: 保留，时间 10:30:45 不变。

### 2.3 链接

[行内链接](https://typora.io "标题")、[引用链接][typora]、[隐式引用][]、<https://typora.io>、https://support.typora.io/Markdown-Reference/ 与 www.example.com。

[文内链接](#23-链接)、[跳到数学](#3-数学)、邮箱 <me@example.com>。

[typora]: https://typora.io
[隐式引用]: https://typora.io "隐式"

### 2.4 图片

![行内图片](images/icon.png) 与文字同行时按原始大小显示。

![单独成段的图片](images/thesis-terminal.png "图片标题作为图注")

<img src="images/photo.jpg" alt="HTML 图片" style="zoom:30%;" />

![引用式图片][pic]

[pic]: images/pattern.webp

### 2.5 HTML

H<sub>2</sub>O、E=mc<sup>2</sup>、<kbd>Ctrl</kbd>+<kbd>S</kbd>、<mark>标记</mark>、<span style="color:red">带颜色的文字</span>、<small>小号</small>、<b>粗</b><i>斜</i>。

<div style="text-align:center">居中的一段文字</div>

<table>
<tr><th>合并表头</th><th colspan="2">跨两列</th></tr>
<tr><td rowspan="2">跨两行</td><td>B1</td><td>C1</td></tr>
<tr><td>B2</td><td>C2</td></tr>
</table>

<details><summary>摘要</summary>
折叠的内容。
</details>

<iframe src="https://www.example.com/embed" width="300" height="200"></iframe>

<video src="https://www.example.com/movie.mp4" controls></video>

<svg xmlns="http://www.w3.org/2000/svg" width="120" height="40" viewBox="0 0 120 40"><rect x="1" y="1" width="118" height="38" fill="none" stroke="#000"/><path d="M10 30L40 10L70 25L110 8" fill="none" stroke="#000"/></svg>

实体 &copy; &amp; &lt; &hellip; &#20013; 与注释<!-- 不可见 -->。

## 3 数学

行内 $a^2+b^2=c^2$、带空格的 $ x_1 + x_2 $、价格 $5 与 $10 不是公式。

$$
\begin{align}
\label{eq:one}
f(x) &= \int_0^x \frac{\sin t}{t}\,dt \\
     &= x - \frac{x^3}{18} + \cdots
\end{align} \tag{1}
$$

引用式 $\eqref{eq:one}$。化学式 $\ce{CO2 + H2O <=> H2CO3}$。

$$
\def\R{\mathbb{R}}
\left\{\, x \in \R : \lvert x \rvert \le 1 \,\right\}
$$

```math
\sum_{n=1}^\infty \frac{1}{n^2} = \frac{\pi^2}{6}
```

## 4 图表

### 4.1 流程图 flow

```flow
st=>start: 开始
op=>operation: 处理数据
cond=>condition: 是否成功？
e=>end: 结束
st->op->cond
cond(yes)->e
cond(no)->op
```

### 4.2 时序图 sequence

```sequence
Title: 问候
张三->李四: 你好，李四
Note right of 李四: 思考中
李四-->张三: 你好，张三
```

### 4.3 Mermaid

```mermaid
flowchart TD
    A[开始] --> B{是否继续？}
    B -->|是| C(处理)
    B -->|否| D((结束))
    C --> B
```

```mermaid
sequenceDiagram
    autonumber
    Alice->>+Bob: 请求
    Note over Alice,Bob: 建立连接
    loop 每秒
        Bob-->>Alice: 心跳
    end
    Bob-->>-Alice: 应答
```

```mermaid
gantt
    title 项目计划
    dateFormat YYYY-MM-DD
    section 设计
    需求分析 :a1, 2026-01-01, 10d
    总体设计 :after a1, 12d
    section 实现
    编码 :2026-01-20, 20d
```

```mermaid
classDiagram
    class Animal {
        +String name
        +eat() void
    }
    Animal <|-- Dog
    Animal <|-- Cat
```

```mermaid
stateDiagram-v2
    [*] --> 空闲
    空闲 --> 运行 : 启动
    运行 --> 空闲 : 停止
    运行 --> [*]
```

```mermaid
pie title 占比
    "甲" : 45
    "乙" : 30
    "丙" : 25
```

```mermaid
erDiagram
    CUSTOMER ||--o{ ORDER : places
    ORDER ||--|{ LINE_ITEM : contains
```

```mermaid
mindmap
  root((主题))
    分支一
      叶子 A
    分支二
```

```mermaid
timeline
    title 大事记
    2024 : 立项
    2025 : 发布 1.0
         : 用户增长
```

```mermaid
gitGraph
    commit
    branch develop
    commit
    checkout main
    merge develop
```

```mermaid
quadrantChart
    title 优先级
    x-axis 低投入 --> 高投入
    y-axis 低收益 --> 高收益
    任务一: [0.3, 0.8]
    任务二: [0.7, 0.4]
```

```mermaid
xychart-beta
    title "月度数据"
    x-axis [一月, 二月, 三月]
    y-axis "数量" 0 --> 100
    bar [30, 60, 80]
    line [20, 50, 90]
```

```mermaid
这不是有效的图表语法 %%% 应保留为代码
```
