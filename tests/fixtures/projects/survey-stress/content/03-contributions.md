# 核心贡献 {#sec:contributions}

核心论文 [@core] 提出把工具输出放入受限的执行环境，规划器只能读取经过标注的摘要，而不能直接执行其中的指令。其流程如图 @fig:flow 所示。

```mermaid
sequenceDiagram
  participant P as 规划器
  participant S as 隔离层
  participant T as 工具
  P->>S: 请求
  S->>T: 调用
  T-->>S: 原始输出
  S-->>P: 带来源标签的摘要
```

Figure: 隔离执行流程 {#fig:flow}

论文在合成基准上报告的结果见表 @tbl:results，数值均为示例。

Table: 合成基准上的结果 {#tbl:results}

| 方法 | 攻击成功率 | 任务完成率 |
|------|-----------:|-----------:|
| 无防御 | 62% | 91% |
| 输入过滤 | 35% | 88% |
| 隔离执行 | 4% | 86% |
