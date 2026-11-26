# Taskbar Monitor

Monitor de recursos leve e nativo para a barra de tarefas do **Windows 11**. Mostra CPU, RAM, GPU, VRAM, temperatura da GPU e rede como um overlay no espaço vazio à esquerda da barra, sem janela extra e sem consumir recursos de verdade (~1 MB de executável, ~36 MB de RAM, CPU próxima de zero).

Escrito em Rust, usando apenas a API do Windows (crate `windows`).

## Recursos

- Indicadores coloridos: verde abaixo de 60, amarelo a partir de 60, vermelho a partir de 80 (limites configuráveis)
- Colunas: CPU, RAM (usado/total), GPU, VRAM (usado/total), temperatura da GPU e rede (↓/↑)
- Limites de uso do **Claude Code** e do **Codex** (janela de 5 h e semanal), com o tempo até o reset no popup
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

## Limites de uso do Claude Code e do Codex

Ative as colunas **Limites do Claude Code** / **Limites do Codex** no menu *Colunas*. Cada coluna mostra o ícone do serviço e, ao lado, o uso da janela de 5 h e, embaixo, o da janela de 7 dias (cores seguem `warn`/`crit`). O popup mostra o tempo até o reset de cada janela.

- **Codex:** consulta o endpoint de uso do ChatGPT a cada 5 s, com o login de `~/.codex/auth.json`.
- **Claude Code:** dois caminhos, valendo o dado mais recente:
  - *Tempo real:* configure o exe como status line em `~/.claude/settings.json`; o Claude Code o executa a cada resposta e ele só grava os limites em `%APPDATA%\TaskbarMonitor\claude-status.json` (não imprime nada):
    ```json
    "statusLine": { "type": "command", "command": "C:/caminho/taskbar-monitor.exe --statusline" }
    ```
  - *Sincronização:* a cada 60 s consulta `api.anthropic.com/api/oauth/usage` com o login de `~/.claude/.credentials.json`, o que também pega o uso feito em outros dispositivos. Não diminua muito esse intervalo: o endpoint responde 429 se for consultado com frequência (o app respeita o `Retry-After`).

Os tokens só são lidos localmente e enviados aos próprios servidores da Anthropic/OpenAI. Esses endpoints não são documentados e podem mudar; se algo falhar, a coluna mostra `--`. Se o token expirar, ele é renovado quando você usar o Claude Code/Codex.

## Compilar

Requisitos: Windows 10/11, [Rust](https://rustup.rs) (toolchain MSVC) e o Windows SDK (para o `rc.exe`, usado ao embutir o ícone).

```
cargo build --release
```

O executável fica em `target/release/taskbar-monitor.exe`.

## Configuração

O arquivo fica em `%APPDATA%\TaskbarMonitor\config.ini` (criado na primeira execução) e é recarregado automaticamente ao salvar.

```ini
columns=cpu,ram,gpu,vram,temp,net,claude,codex
interval_ms=1000
warn=60
crit=80
temp_warn=60
temp_crit=80
theme=auto            # auto, dark ou light
font=inter            # inter, segoe, bahnschrift ou consolas
layout=standard       # standard, compact ou inline
all_monitors=false    # true para exibir em todos os monitores
claude_poll_s=60      # consulta ao servidor do Claude Code (mín. 30)
codex_poll_s=5        # consulta ao servidor do Codex (mín. 5)
```

## Licença

Código sob a [licença MIT](LICENSE). A fonte Inter (embutida) é distribuída sob a SIL Open Font License 1.1 (`assets/Inter-LICENSE.txt`).

Os ícones do Claude Code e do Codex (`assets/*.a8`, máscaras alfa 128x128) vêm do projeto [lobehub/lobe-icons](https://github.com/lobehub/lobe-icons) (MIT); as marcas pertencem à Anthropic e à OpenAI.
