# Taskbar Monitor

Monitor de recursos leve e nativo para a barra de tarefas do **Windows 11**. Mostra CPU, RAM, GPU, VRAM, temperatura da GPU e rede como um overlay no espaço vazio à esquerda da barra, sem janela extra e sem consumir recursos de verdade (~1 MB de executável, ~36 MB de RAM, CPU próxima de zero).

Escrito em Rust, usando apenas a API do Windows (crate `windows`).

## Recursos

- Indicadores coloridos: verde abaixo de 60, amarelo a partir de 60, vermelho a partir de 80 (limites configuráveis)
- Colunas: CPU, RAM (usado/total), GPU, VRAM (usado/total), temperatura da GPU e rede (↓/↑)
- Popup com os processos que mais usam CPU e memória ao passar o mouse
- Layouts: padrão (3 linhas), compacto (2 linhas) e linha única
- Fontes: Inter (embutida), Segoe UI, Bahnschrift e Consolas
- Tema claro/escuro automático (segue o Windows)
- Vários monitores: opção para exibir também nas barras dos monitores secundários
- O popup não aparece quando há um app ou jogo em tela cheia
- Ícone na bandeja com menu (o menu permanece aberto ao marcar opções)
- Inicia com o Windows (opcional) e instância única

A leitura de GPU usa a NVML, então **GPU, VRAM e temperatura exigem uma placa NVIDIA** com driver instalado. Sem ela, essas colunas mostram `--`.

## Uso

Baixe/compile o executável e abra-o. Clique com o botão direito no overlay ou no ícone da bandeja para configurar.

## Compilar

Requisitos: Windows 10/11, [Rust](https://rustup.rs) (toolchain MSVC) e o Windows SDK (para o `rc.exe`, usado ao embutir o ícone).

```
cargo build --release
```

O executável fica em `target/release/taskbar-monitor.exe`.

## Configuração

O arquivo fica em `%APPDATA%\TaskbarMonitor\config.ini` (criado na primeira execução) e é recarregado automaticamente ao salvar.

```ini
columns=cpu,ram,gpu,vram,temp,net
interval_ms=1000
warn=60
crit=80
temp_warn=60
temp_crit=80
theme=auto            # auto, dark ou light
font=inter            # inter, segoe, bahnschrift ou consolas
layout=standard       # standard, compact ou inline
all_monitors=false    # true para exibir em todos os monitores
```

## Licença

Código sob a [licença MIT](LICENSE). A fonte Inter (embutida) é distribuída sob a SIL Open Font License 1.1 (`assets/Inter-LICENSE.txt`).
