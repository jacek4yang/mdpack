# Typora 笔记：打包演示

Typora 不转义路径中的空格：

![image-20261225](images/typora user images/image 1.png)

同名但内容不同的图片会得到不同的名字：![](images/icon.png) 与 ![](images/other/icon.png)。

内容相同的图片只打包一次：![copy](images/other/photo-copy.jpg) ![photo](images/photo.jpg)

引用式图片 ![截图][shot]，HTML 图片 <img src="images/pattern.webp" alt="x" style="zoom:50%;" />，URL 编码 ![](images/typora%20user%20images/image%201.png)。

附件：[实验数据](data/results.csv)、[同一文档内](#typora-笔记打包演示)、[网站](https://example.com)。

```md
![代码块中的链接保持不变](images/icon.png)
```

[shot]: <images/screenshot.png> "引用式图片的标题"
