# 健康运动 - 任务运行器（just）
# 默认 shell 用 sh（Git Bash）；Windows 上若没有 sh，可改为 set shell := ["powershell.exe", "-NoProfile", "-Command"]

set shell := ["sh", "-c"]

# 列出全部可用命令
default:
    @just --list

# 构建（debug）
build:
    cargo build

# 运行应用
run:
    cargo run

# 清理构建产物（target/）
clean:
    cargo clean

# 运行单元测试
test:
    cargo test

# 发布构建（优化，产物在 target/release）
release:
    cargo build --release

# 部署到 C 盘的 workshop 文件夹。
# 注意：写入 C:\ 根目录通常需要管理员权限——请以「管理员身份」运行 just，否则 cp 会失败。
deploy-workshop:
    cargo build --release
    mkdir -p /c/workshop
    cp -f target/release/health-motion.exe /c/workshop/health-motion.exe
    @echo "已部署到 C:\\workshop\\health-motion.exe"
    @echo "提示：开机自启用的就是这个路径的 exe（由应用内「开机自启」开关写入注册表）。"
