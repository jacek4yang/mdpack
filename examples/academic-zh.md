---
title: 面向端侧部署的轻量级视觉 Transformer 研究
subtitle: A Lightweight Vision Transformer for On-Device Inference
author: [张三, 李四, Jane Doe]
date: 2026 年 12 月
abstract: |
  视觉 Transformer（ViT）在图像识别任务中表现优异，但其计算量与显存占用限制了端侧部署。本文提出一种结合局部窗口注意力与通道重参数化的轻量结构，在 ImageNet-1K 上以 22.0M 参数取得 83.4% 的 Top-1 准确率，推理延迟较 ViT-B/16 降低约 61%。
keywords: [视觉 Transformer, 模型压缩, 窗口注意力, on-device inference]
---

# 引言

自 Vaswani 等人提出自注意力机制以来[^vaswani]，Transformer 逐渐成为序列建模的主流结构。Dosovitskiy 等人将其引入视觉领域，提出了 ViT[^vit]。然而，自注意力的计算复杂度随 token 数量呈二次增长，在移动设备上往往难以满足“实时推理”的要求——这正是本文关注的问题。

现有工作大致沿**两条路线**展开：一是*减少 token 数量*，例如 token pruning 与 token merging；二是*限制注意力范围*，例如 Swin Transformer 的窗口注意力。本文的主要贡献如下：

1. 提出局部窗口与全局摘要相结合的注意力形式（见[第 2 节](#方法)），复杂度降为线性；
2. 设计通道重参数化模块，训练时多分支、推理时单分支：
   1. 训练阶段使用 $3\times3$、$1\times1$ 与恒等三条分支；
   2. 推理阶段合并为单个卷积，不改变输出；
      - 合并过程无需重新训练；
      - 数值误差低于 $10^{-6}$。
3. 在三个公开数据集上验证了方法的有效性。

# 方法

## 窗口注意力

设输入特征为 $\mathbf{X}\in\mathbb{R}^{n\times d}$，查询、键、值分别由线性映射得到，则标准的缩放点积注意力为：

$$
\operatorname{Attention}(\mathbf{Q},\mathbf{K},\mathbf{V})
  = \operatorname{softmax}\left(\frac{\mathbf{Q}\mathbf{K}^{\top}}{\sqrt{d_k}}\right)\mathbf{V}
\tag{1}
$$

其中 $d_k$ 为键向量的维度。将特征划分为 $w$ 个窗口后，总计算量由 $\mathcal{O}(n^2 d)$ 降为 $\mathcal{O}(n w d)$。训练目标由分类损失与蒸馏损失加权构成：

$$
\begin{aligned}
\mathcal{L} &= (1-\lambda)\,\mathcal{L}_{\mathrm{CE}} + \lambda\,\mathcal{L}_{\mathrm{KD}} \\
\mathcal{L}_{\mathrm{KD}} &= \tau^2 \sum_{i=1}^{C} p_i^{(\tau)} \log \frac{p_i^{(\tau)}}{q_i^{(\tau)}}
\end{aligned}
\tag{2}
$$

式中 $\tau$ 为温度系数，$p_i^{(\tau)}$ 与 $q_i^{(\tau)}$ 分别为教师与学生网络的软化输出。

## 整体结构

整体结构如图 1 所示。输入图像首先经过卷积 stem 下采样，随后依次通过四个阶段。

![网络整体结构](images/architecture.svg)

> 设计原则：优先保证推理图的规整性。规整的算子序列比更低的理论 FLOPs 更能反映真实延迟，这一点在 NPU 上尤为明显。

核心模块的实现如下，完整代码见 [GitHub](https://github.com/example/lite-vit)：

```python
class WindowAttention(nn.Module):
    """局部窗口注意力 with global summary tokens."""

    def __init__(self, dim: int, heads: int, window: int = 7):
        super().__init__()
        self.scale = (dim // heads) ** -0.5
        self.qkv = nn.Linear(dim, dim * 3, bias=False)

    def forward(self, x):
        q, k, v = self.qkv(x).chunk(3, dim=-1)
        attn = (q @ k.transpose(-2, -1)) * self.scale  # 缩放点积
        return attn.softmax(dim=-1) @ v
```

# 实验

## 对比结果

表 1　ImageNet-1K 上的结果对比

| 模型 | 参数量 (M) | FLOPs (G) | 延迟 (ms) | Top-1 (%) |
|:-----|----------:|----------:|---------:|---------:|
| ResNet-50 | 25.6 | 4.1 | 31.2 | 76.1 |
| DeiT-S | 22.1 | 4.6 | 38.5 | 79.8 |
| Swin-T | 28.3 | 4.5 | 44.7 | 81.3 |
| ViT-B/16 | 86.6 | 17.6 | 128.4 | 81.8 |
| **本文方法** | **22.0** | **3.9** | **49.9** | **83.4** |

可以看到，本文方法在参数量相近的条件下取得了更高的准确率。延迟在骁龙 8 Gen 3 平台上以 FP16 精度测得，取 100 次运行的平均值[^latency]。

## 消融实验

表 2　各组件的作用及说明

| 配置 | Top-1 (%) | 说明 |
|------|:---------:|------|
| 基线 | 80.2 | 仅使用窗口注意力，不含全局摘要，也不使用重参数化卷积 |
| + 全局摘要 | 82.1 | 每个窗口引入 1 个 summary token，跨窗口交换信息 |
| + 重参数化 | 82.9 | 推理时合并为单分支，延迟基本不变 |
| + 知识蒸馏 | 83.4 | 教师网络为 RegNetY-16GF，温度系数 $\tau=3$ |

# 结论

本文提出的结构在精度与延迟之间取得了较好的平衡。后续工作将探索量化感知训练，并在更多硬件平台上评估其表现。

[^vaswani]: Vaswani A, Shazeer N, Parmar N, et al. Attention is all you need[C]//Advances in Neural Information Processing Systems. 2017: 5998-6008.
[^vit]: Dosovitskiy A, Beyer L, Kolesnikov A, et al. An image is worth 16x16 words: Transformers for image recognition at scale[C]//ICLR. 2021.
[^latency]: 测试时关闭动态调频，环境温度为 25 ℃。示例文档中的全部数据均为虚构。
