import { defineUserConfig, PageHeader } from "vuepress";
import { viteBundler } from "@vuepress/bundler-vite";
import { defaultTheme } from "@vuepress/theme-default";
import { path } from "@vuepress/utils";

import { googleAnalyticsPlugin } from "@vuepress/plugin-google-analytics";
import { registerComponentsPlugin } from "@vuepress/plugin-register-components";

function htmlDecode(input: string): string {
    return input.replace("&#39;", "'").replace("&amp;", "&").replace(
        "&quot;",
        '"',
    );
}

function fixPageHeader(header: PageHeader) {
    header.title = htmlDecode(header.title);
    header.children.forEach((child) => fixPageHeader(child));
}

export default defineUserConfig({
    lang: "en-GB",
    title: "Git-Tool",
    description: "Keep your repos organized without having to try.",

    head: [
        ["meta", {
            name: "description",
            content:
                "Documentation for Git-Tool, a powerful command-line helper which keeps your Git repositories organized automatically.",
        }],
        ["link", { rel: "icon", href: "/favicon.ico" }],
        ["script", {
            async: "",
            src: "https://analytics.sierrasoftworks.com/tracker.js",
            "data-api": "https://analytics.sierrasoftworks.com",
            "data-auto-capture-exceptions": "true"
        }],
    ],

    // The theme helper imports a VuePress `@temp` module, which only resolves when
    // it is bundled into the SSR build rather than loaded from node_modules.
    bundler: viteBundler({
        viteOptions: { ssr: { noExternal: ["@vuepress/theme-helper"] } },
    }),

    extendsPage(page, _app) {
        const fixedHeaders = page.headers || [];
        fixedHeaders.forEach((header) => fixPageHeader(header));
    },

    theme: defaultTheme({
        logo: "https://cdn.sierrasoftworks.com/logos/icon.png",

        socialLinks: [
            { icon: "github", link: "https://github.com/SierraSoftworks/git-tool" },
        ],

        editLink: {
            pattern: "https://github.com/SierraSoftworks/git-tool/edit/main/docs/:path",
            text: "Edit this page on GitHub",
        },

        nav: [
            {
                text: "Getting Started",
                link: "/guide/",
            },
            {
                text: "Commands",
                items: [
                    { link: "/commands/README.md" },
                    { link: "/commands/repos.md" },
                    { link: "/commands/scratch.md" },
                    { link: "/commands/dev.md" },
                    { link: "/commands/tasks.md" },
                    { link: "/commands/config.md" },
                    { link: "/commands/setup.md" },
                ],
            },
            {
                text: "Configuration",
                items: [
                    { link: "/config/README.md" },
                    { link: "/config/apps.md" },
                    { link: "/config/services.md" },
                    { link: "/config/features.md" },
                    { link: "/config/registry.md" },
                    { link: "/config/templates.md" },
                ],
            },
            {
                text: "Download",
                link: "https://github.com/SierraSoftworks/git-tool/releases",
                target: "_blank",
            },
            {
                text: "Report an Issue",
                link:
                    "https://github.com/SierraSoftworks/git-tool/issues/new/choose",
                target: "_blank",
            },
        ],

        sidebar: {
            "/guide/": [
                {
                    text: "Getting Started",
                    items: [
                        { link: "/guide/README.md" },
                        { link: "/guide/installation.md" },
                        { link: "/guide/usage.md" },
                        { link: "/guide/github.md" },
                        { link: "/guide/updates.md" },
                        { link: "/guide/migrating-v3.md" },
                        { link: "/guide/migrating-v4.md" },
                        { link: "/guide/reporting-errors.md" },
                        { link: "/guide/faq.md" },
                    ],
                },
            ],
            "/commands/": [
                {
                    text: "Commands",
                    items: [
                        { link: "/commands/README.md" },
                        { link: "/commands/repos.md" },
                        { link: "/commands/scratch.md" },
                        { link: "/commands/dev.md" },
                        { link: "/commands/tasks.md" },
                        { link: "/commands/config.md" },
                        { link: "/commands/setup.md" },
                    ],
                },
            ],
            "/config/": [
                {
                    text: "Configuration",
                    items: [
                        { link: "/config/README.md" },
                        { link: "/config/apps.md" },
                        { link: "/config/services.md" },
                        { link: "/config/features.md" },
                        { link: "/config/registry.md" },
                        { link: "/config/templates.md" },
                    ],
                },
            ],
        },
    }),

    plugins: [
        googleAnalyticsPlugin({ id: "G-BF54T4NKMN" }),
        registerComponentsPlugin({
            componentsDir: path.resolve(__dirname, "./components"),
        }),
    ],
});
