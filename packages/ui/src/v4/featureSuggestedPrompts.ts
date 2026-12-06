/* eslint-disable max-lines -- 推荐语料按表格逐条维护，集中放置便于对照审核。 */
import finderIcon from "@/onboarding/assets/finder.png";
import terminalIcon from "@/onboarding/assets/terminal.png";
import documentsIcon from "@/assets/plugin-icons/documents.png";
import pdfIcon from "@/assets/plugin-icons/pdf.png";
import presentationsIcon from "@/assets/plugin-icons/presentations.png";
import spreadsheetsIcon from "@/assets/plugin-icons/spreadsheets.png";
import browserUseIcon from "@/assets/plugin-icons/browser-use.png";
import gitlabIcon from "@/assets/plugin-icons/gitlab.png";
import type { DraftSuggestedPromptItem } from "@/v4/draftSuggestedPromptItems.js";

type FeatureRecommendedPrompt = DraftSuggestedPromptItem & {
  mode: "office" | "coding";
};

// 本期推荐按模式硬分池；展示文案和填入正文分别维护。
export const featureSuggestedPrompts: FeatureRecommendedPrompt[] = [
  {
    id: "feature-office-meeting-action-items",
    mode: "office",
    iconUrl: documentsIcon,
    iconStyle: "plugin",
    label: {
      cn: "会议纪要转行动清单",
      en: "Turn meeting notes into action items",
    },
    description: {
      cn: "提取待办事项、负责人与截止日期",
      en: "Extract owners, deliverables, and due dates",
    },
    prompt: {
      cn: "请使用 [@Word文档](plugin://documents@nibi-official) 帮我整理下面这段会议记录或录音转写：按主题归纳结论，提取每项待办的负责人、时间节点和依赖项，并标出仍待拍板的问题，最后输出一份可直接发送团队同步的纪要文档。请先让我粘贴会议内容或选择本地文件。",
      en: "Use [@Documents](plugin://documents@nibi-official) to organize my meeting notes or transcript into decisions, action items with owners and due dates, and open questions ready to share with the team. Ask me to paste the notes or select a local file first.",
    },
    plugin: {
      stableId: "documents@nibi-official",
      label: { cn: "Word文档", en: "Documents" },
    },
  },
  {
    id: "feature-office-spreadsheet-reconcile",
    mode: "office",
    iconUrl: spreadsheetsIcon,
    iconStyle: "plugin",
    label: {
      cn: "多表对账与差异核查",
      en: "Reconcile spreadsheets and flag mismatches",
    },
    description: {
      cn: "对比多份明细并标出异常差异行",
      en: "Compare sheets, isolate diffs, and highlight outliers",
    },
    prompt: {
      cn: "请使用 [@电子表格](plugin://spreadsheets@nibi-official) 帮我核对当前工作区或我提供的多份 Excel / CSV 明细表：按关键字段对齐记录，统计金额与数量差异、漏项和重复项，并生成带差异汇总页与条件高亮的新表格；未找到数据源时先让我选择文件。",
      en: "Use [@Spreadsheets](plugin://spreadsheets@nibi-official) to compare Excel or CSV tables I select, match records by key columns, summarize missing, duplicate, or mismatched amounts, and output a reconciled workbook with highlighted discrepancies.",
    },
    plugin: {
      stableId: "spreadsheets@nibi-official",
      label: { cn: "电子表格", en: "Spreadsheets" },
    },
  },
  {
    id: "feature-office-weekly-deck",
    mode: "office",
    iconUrl: presentationsIcon,
    iconStyle: "plugin",
    label: {
      cn: "周报一键转汇报 PPT",
      en: "Turn weekly notes into a status deck",
    },
    description: {
      cn: "提炼进展、风险与下周计划成幻灯片",
      en: "Distill progress, blockers, and next steps into slides",
    },
    prompt: {
      cn: "请使用 [@演示文档](plugin://presentations@nibi-official) 结合我提供的文本、纪要或本地文档，制作一套结构清晰的周会汇报 PPT：涵盖核心成果、量化进度、风险与需要协调的资源、下周计划，每页保持重点突出、图表数据标明来源，不编造未提供的数据。",
      en: "Use [@Presentations](plugin://presentations@nibi-official) to turn my notes or local files into a concise status deck covering key outcomes, metrics, blockers needing support, and next steps, citing sources for all numbers.",
    },
    plugin: {
      stableId: "presentations@nibi-official",
      label: { cn: "演示文档", en: "Presentations" },
    },
  },
  {
    id: "feature-office-workspace-audit",
    mode: "office",
    iconUrl: finderIcon,
    label: {
      cn: "梳理目录占用与大文件",
      en: "Audit folder storage and large files",
    },
    description: {
      cn: "按类型统计体积，只给清理建议不删改",
      en: "Rank space hogs safely before deleting anything",
    },
    prompt: {
      cn: "帮我检查当前工作区或我指定目录的磁盘占用，按目录与文件类型统计体积最大的文件、重复副本和临时缓存，标明哪些属于可安全清理项、哪些不要动；只生成清理评估报告，先不要删除或移动任何文件。",
      en: "Inspect storage usage in this workspace or a folder I choose, group large files, duplicates, and temporary caches by safety level, and present a cleanup report without deleting or moving any files.",
    },
  },
  {
    id: "feature-office-contract-pdf-review",
    mode: "office",
    iconUrl: pdfIcon,
    iconStyle: "plugin",
    label: {
      cn: "PDF 合同条款与风险审阅",
      en: "Review a PDF contract for key risks",
    },
    description: {
      cn: "标出付款、违约、续约与权责约束",
      en: "Flag payment, liability, and auto-renewal clauses",
    },
    prompt: {
      cn: "请使用 [@PDF](plugin://pdf@nibi-official) 审阅我提供的 PDF 合同或协议：逐项提取付款周期、验收标准、违约责任、自动续约与知识产权归属条款，列出潜在不对等或模糊表述并附修改建议。先请我提供文档或确认文件路径。",
      en: "Use [@PDF](plugin://pdf@nibi-official) to review a contract I provide: extract payment terms, acceptance criteria, liability caps, auto-renewal traps, and IP clauses, then summarize ambiguous or one-sided risks with suggested revisions.",
    },
    plugin: {
      stableId: "pdf@nibi-official",
      label: { cn: "PDF", en: "PDF" },
    },
  },
  {
    id: "feature-office-web-digest",
    mode: "office",
    iconUrl: browserUseIcon,
    iconStyle: "plugin",
    label: {
      cn: "网页长文与公告速读提炼",
      en: "Summarize long articles or public notices",
    },
    description: {
      cn: "读取指定页面，汇总要点并附原文链接",
      en: "Read pages I share and extract key facts with links",
    },
    prompt: {
      cn: "请使用 [@浏览器操作](plugin://browser-use@nibi-official) 打开我给出的网页链接或行业主题页面，阅读正文后提炼核心结论、关键时间与数字、对实际工作的影响以及原文出处链接；遇到需要登录或付费墙的页面直接说明，不要猜测未读取的内容。",
      en: "Use [@Browser Use](plugin://browser-use@nibi-official) to read a public link or topic page I share, summarize key takeaways, dates, figures, and practical implications with source URLs, and note any paywalled or gated content.",
    },
    plugin: {
      stableId: "browser-use@nibi-official",
      label: { cn: "浏览器操作", en: "Browser Use" },
    },
  },
  {
    id: "feature-office-data-chart-workbook",
    mode: "office",
    iconUrl: spreadsheetsIcon,
    iconStyle: "plugin",
    label: {
      cn: "汇总业务数据并生成图表",
      en: "Aggregate metrics and build visual charts",
    },
    description: {
      cn: "整理原始明细、算透视对比并配趋势图",
      en: "Turn raw rows into pivot summaries and charts",
    },
    prompt: {
      cn: "请使用 [@电子表格](plugin://spreadsheets@nibi-official) 处理我提供的数据表或统计结果，清洗空值与格式差异，按维度完成同比/环比及占比汇总，并生成清晰可直接放入汇报的图表与关键结论摘要。请先让我指定表格文件或粘贴数据。",
      en: "Use [@Spreadsheets](plugin://spreadsheets@nibi-official) to clean raw tabular data I provide, compute period-over-period comparisons and breakdowns, and build clean presentation-ready charts alongside a short takeaway summary.",
    },
    plugin: {
      stableId: "spreadsheets@nibi-official",
      label: { cn: "电子表格", en: "Spreadsheets" },
    },
  },
  {
    id: "feature-office-weekly-schedule",
    mode: "office",
    iconUrl: terminalIcon,
    label: {
      cn: "定期工作复盘与日程梳理",
      en: "Schedule recurring work recaps and plans",
    },
    description: {
      cn: "按周/日整理待办优先级，仅基于真实记录",
      en: "Build daily or weekly recaps grounded in notes",
    },
    prompt: {
      cn: "帮我配置一个定时任务（可选工作日早晨或每周五下午），协助梳理阶段产出、卡点与下一步三项高优事项。设置前先确认运行频率及可参考的工作目录/笔记路径；所有总结只基于可查证文件，不虚构未完成的进度。",
      en: "Help me set up a recurring recap schedule (workday mornings or Friday afternoons) that summarizes recent outputs, open blockers, and top three next priorities based strictly on verifiable notes or workspace files.",
    },
  },
  {
    id: "feature-office-exec-brief",
    mode: "office",
    iconUrl: documentsIcon,
    iconStyle: "plugin",
    label: {
      cn: "长文档提炼一页执行摘要",
      en: "Distill a long doc into a one-page brief",
    },
    description: {
      cn: "压缩背景、结论、成本与待确认决策",
      en: "Condense goals, evidence, trade-offs, and asks",
    },
    prompt: {
      cn: "请使用 [@Word文档](plugin://documents@nibi-official) 读取我提供的长文档、方案或报告，撰写一页纸管理层执行摘要：写清背景目标、核心结论与数据依据、可选方案与成本取舍，以及需要决策的具体事项，保持语言精炼可转发。",
      en: "Use [@Documents](plugin://documents@nibi-official) to condense a long proposal or report into a crisp one-page executive brief covering context, key evidence, trade-offs across options, and clear decisions needed.",
    },
    plugin: {
      stableId: "documents@nibi-official",
      label: { cn: "Word文档", en: "Documents" },
    },
  },
  {
    id: "feature-office-pdf-invoice-ledger",
    mode: "office",
    iconUrl: pdfIcon,
    iconStyle: "plugin",
    label: {
      cn: "批量 PDF 单据明细台账化",
      en: "Extract PDF receipts into a structured table",
    },
    description: {
      cn: "识别发票日期、金额与商户，汇总成清单",
      en: "Parse dates, vendors, and totals for quick review",
    },
    prompt: {
      cn: "请使用 [@PDF](plugin://pdf@nibi-official) 批量读取指定文件夹内的 PDF 发票、报销单或收据，提取开票日期、销售方、金额、税额与项目摘要，合并生成便于核对和导出报销的明细台账；无法识别或字段缺失的文件逐一列出提示人工复核。",
      en: "Use [@PDF](plugin://pdf@nibi-official) to extract dates, vendors, subtotals, tax, and descriptions from PDF invoices or receipts in a folder I pick, compile them into a reconciliation table, and flag unreadable items.",
    },
    plugin: {
      stableId: "pdf@nibi-official",
      label: { cn: "PDF", en: "PDF" },
    },
  },
  {
    id: "feature-office-proposal-to-slides",
    mode: "office",
    iconUrl: presentationsIcon,
    iconStyle: "plugin",
    label: {
      cn: "文档大纲转演示与演讲稿",
      en: "Convert a proposal into slides and notes",
    },
    description: {
      cn: "拆解章节结构并配齐逐页发言要点",
      en: "Structure slides cleanly with speaker talking points",
    },
    prompt: {
      cn: "请使用 [@演示文档](plugin://presentations@nibi-official) 把我现有的方案文档或大纲拆成逻辑连贯的演示文稿：控制每页信息密度，突出一页一观点，并为关键页补充简明的演讲备注与提问应对准备。",
      en: "Use [@Presentations](plugin://presentations@nibi-official) to convert a written proposal or outline into focused slides with one clear takeaway per slide plus speaker notes and likely Q&A points.",
    },
    plugin: {
      stableId: "presentations@nibi-official",
      label: { cn: "演示文档", en: "Presentations" },
    },
  },
  {
    id: "feature-office-downloads-cleanup-plan",
    mode: "office",
    iconUrl: finderIcon,
    label: {
      cn: "下载目录分类归档方案",
      en: "Plan a clean Downloads folder layout",
    },
    description: {
      cn: "按文档、压缩包、安装包先列清单再整理",
      en: "Group docs, archives, and installers for review first",
    },
    prompt: {
      cn: "帮我扫描下载文件夹，把散落文件按文档/表格、安装包、压缩包、图片截屏和过期临时文件分类归组，先给出可预览的移动清单及预计节省空间，等我确认哪些要移走或归档后再执行任何变更。",
      en: "Scan my Downloads folder, group files into documents, archives, installers, screenshots, and stale downloads, and show a preview plan with estimated space savings before moving or archiving anything.",
    },
  },
  {
    id: "feature-coding-repo-start",
    mode: "coding",
    iconUrl: terminalIcon,
    label: {
      cn: "帮我看懂并运行当前仓库",
      en: "Help me understand and run this repository",
    },
    prompt: {
      cn: "帮我快速了解当前打开的仓库是做什么的、主要功能在哪里，以及在这台电脑上怎样启动它。请实际尝试运行一个最核心的流程，最后给我一份简明上手说明，标出关键文件、运行结果和遇到的阻碍；如果当前没有打开仓库，先让我选择一个。",
      en: "Help me understand what the open repository does, where its main features live, and how to run it on this computer. Try one core workflow, then give me a concise guide with key files, what ran successfully, and any blockers. If no repository is open, ask me to select one.",
    },
  },
  {
    id: "feature-coding-branch-review",
    mode: "coding",
    iconUrl: gitlabIcon,
    iconStyle: "plugin",
    label: {
      cn: "帮我检查当前分支提交前的问题",
      en: "Check this branch before I submit it",
    },
    prompt: {
      cn: "请检查当前打开的仓库里这个分支准备提交的改动。先确认它相对哪个目标分支，再结合改动涉及的功能找出明确的错误、兼容性风险和遗漏的边界；按严重程度告诉我问题、代码位置、触发方式和建议。如果没有发现可确认的问题，也说明检查了什么和仍需验证什么。",
      en: "Review the changes on the current branch of the open repository before I submit them. Identify the target branch, then look for concrete bugs, compatibility risks, and missed edge cases in the affected features. Rank findings by severity with code locations, triggers, and suggestions. If nothing is confirmed, tell me what was checked and what still needs verification.",
    },
  },
  {
    id: "feature-coding-check-failures",
    mode: "coding",
    iconUrl: terminalIcon,
    label: {
      cn: "帮我运行项目现有检查并定位失败",
      en: "Run the existing checks and diagnose failures",
    },
    prompt: {
      cn: "帮我检查当前仓库现有的代码检查和测试能否通过。请优先运行项目已经配置、在当前环境可执行的检查；如果失败，定位最可能的原因，区分本分支引入的问题和原有问题，并给我可执行的修复建议。不要把没运行的检查写成通过，也先不要大范围改代码。",
      en: "Check whether the open repository’s existing code checks and tests pass. Run the checks already configured and feasible in this environment. For failures, identify likely causes, separate issues introduced by this branch from existing ones, and suggest actionable fixes. Do not call unrun checks passes or make broad code changes yet.",
    },
  },
  {
    id: "feature-coding-mr-summary",
    mode: "coding",
    iconUrl: gitlabIcon,
    iconStyle: "plugin",
    label: {
      cn: "帮我整理当前分支的 MR 描述",
      en: "Draft a merge request description for this branch",
    },
    prompt: {
      cn: "请根据当前仓库这个分支相对目标分支的实际改动，帮我写一份可以直接检查的 MR 描述：说明改动目的、用户可见的变化、主要实现、验证结果和已知风险。没有运行过的验证请明确标为未验证；如果目标分支不明确，先向我确认。先给我草稿，不要直接发布 MR。",
      en: "Draft a merge request description from this branch’s actual changes against its target branch. Cover the purpose, user-visible behavior, main implementation, verification results, and known risks. Mark checks that were not run as unverified. Ask me if the target branch is unclear. Show me the draft without publishing the MR.",
    },
  },
  {
    id: "feature-coding-browser-deployed",
    mode: "coding",
    iconUrl: browserUseIcon,
    iconStyle: "plugin",
    label: {
      cn: "帮我检查刚部署的网站有没有明显错误",
      en: "Check a deployed website for obvious problems",
    },
    prompt: {
      cn: "请使用 [@浏览器操作](plugin://browser-use@nibi-official) 打开 [测试地址]，像首次访问的用户一样检查首页导航、主要入口和一个无需登录即可完成的流程。找出无法打开的页面、失效操作或明显的内容与布局错误，附复现步骤、页面地址和截图。不要注册、付款或提交真实信息；登录后的部分标为未覆盖。",
      en: "Use [@Browser Use](plugin://browser-use@nibi-official) to open [test URL] and check its navigation, main entry points, and one flow available without signing in. Report broken pages, controls, content, or layout with reproduction steps, URLs, and screenshots. Do not register, pay, or submit real information; mark signed-in areas as not covered.",
    },
    plugin: {
      stableId: "browser-use@nibi-official",
      label: { cn: "浏览器操作", en: "Browser Use" },
    },
  },
  {
    id: "feature-coding-scheduled-ci",
    mode: "coding",
    iconUrl: gitlabIcon,
    iconStyle: "plugin",
    label: {
      cn: "每天检查当前仓库有没有新的 CI 失败",
      en: "Check this repository for new CI failures daily",
    },
    prompt: {
      cn: "帮我为当前打开的仓库设置一个每个工作日上午 9 点运行的定时任务，查看远端过去 24 小时新增的 CI 失败。只报告仍需处理的失败，列出失败的流水线或任务、对应分支与提交、错误证据和建议的下一步；没有新的失败就简短说明。若仓库没有远端 CI 或运行环境无权访问，创建前先告诉我。",
      en: "Set up a scheduled task for 9 a.m. every workday for the open repository. Check its remote CI for failures newly seen in the past 24 hours. Report only failures that still need attention, with the pipeline or job, branch and commit, error evidence, and a next step. Give a brief all-clear if there are none. Tell me before creating the task if the repository has no remote CI or the scheduled environment cannot access it.",
    },
  },
  {
    id: "feature-coding-scheduled-weekly-changes",
    mode: "coding",
    iconUrl: gitlabIcon,
    iconStyle: "plugin",
    label: {
      cn: "每周汇总当前仓库的改动和待处理风险",
      en: "Summarize this repository’s changes and risks weekly",
    },
    prompt: {
      cn: "帮我为当前打开的仓库设置一个每周五下午 5 点运行的定时任务，回顾这一周合入的改动和仍未解决的失败或阻塞。给我一份简短周报，按功能变化、验证情况和下周需要关注的风险整理，并附对应提交、MR 或 CI 链接。不要把尚未合入的改动写成已完成；如果任务运行环境无法访问仓库或远端，创建前先说明。",
      en: "Set up a scheduled task for 5 p.m. every Friday for the open repository. Review changes merged this week and failures or blockers still open. Send me a short update grouped by feature changes, verification, and risks to watch next week, with commit, merge request, or CI links. Do not call unmerged work complete. Tell me before creating the task if its environment cannot access the repository or remote.",
    },
  },
];

export function getRecommendedPromptPool(isOfficeMode: boolean): DraftSuggestedPromptItem[] {
  const mode = isOfficeMode ? "office" : "coding";
  return featureSuggestedPrompts.filter((item) => item.mode === mode);
}
