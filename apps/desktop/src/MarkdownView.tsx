import { useMemo } from "react";
import { marked } from "marked";
import DOMPurify from "dompurify";

interface MarkdownViewProps {
  source: string;
}

export default function MarkdownView({ source }: MarkdownViewProps) {
  const html = useMemo(() => {
    const raw = marked.parse(source, { async: false, gfm: true, breaks: true }) as string;
    return DOMPurify.sanitize(raw);
  }, [source]);

  return (
    <div
      className="max-w-3xl mx-auto text-sm text-neutral-200 leading-relaxed
        [&_h1]:text-xl [&_h1]:font-semibold [&_h1]:text-neutral-100 [&_h1]:border-b [&_h1]:border-[#333336] [&_h1]:pb-2 [&_h1]:mt-4 [&_h1]:mb-3
        [&_h2]:text-lg [&_h2]:font-semibold [&_h2]:text-neutral-100 [&_h2]:mt-5 [&_h2]:mb-2
        [&_h3]:text-base [&_h3]:font-semibold [&_h3]:text-neutral-100 [&_h3]:mt-4 [&_h3]:mb-1.5
        [&_p]:my-2.5 [&_ul]:list-disc [&_ul]:pl-6 [&_ul]:my-2 [&_ol]:list-decimal [&_ol]:pl-6 [&_ol]:my-2 [&_li]:my-1
        [&_code]:font-mono [&_code]:text-xs [&_code]:bg-[#252526] [&_code]:border [&_code]:border-[#333336] [&_code]:px-1.5 [&_code]:py-0.5 [&_code]:rounded
        [&_pre]:bg-[#141414] [&_pre]:border [&_pre]:border-[#2e2e2e] [&_pre]:rounded-lg [&_pre]:p-3 [&_pre]:overflow-x-auto [&_pre]:my-3
        [&_pre_code]:bg-transparent [&_pre_code]:border-0 [&_pre_code]:p-0
        [&_blockquote]:border-l-2 [&_blockquote]:border-[#3a3a3d] [&_blockquote]:pl-3 [&_blockquote]:text-neutral-400 [&_blockquote]:my-3
        [&_table]:w-full [&_table]:border-collapse [&_table]:my-3 [&_table]:text-xs
        [&_th]:border [&_th]:border-[#333336] [&_th]:bg-[#252526] [&_th]:px-2.5 [&_th]:py-1.5 [&_th]:text-left [&_th]:font-semibold
        [&_td]:border [&_td]:border-[#2e2e2e] [&_td]:px-2.5 [&_td]:py-1.5
        [&_a]:text-[#60a5fa] [&_a]:underline [&_hr]:border-[#333336] [&_hr]:my-4"
      dangerouslySetInnerHTML={{ __html: html }}
    />
  );
}
