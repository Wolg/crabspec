<?php

declare(strict_types=1);

namespace App\Articles\Actions\Articles;

use App\Articles\Models\Article;
use App\Articles\Models\Tag;
use App\Articles\Requests\StoreArticleRequest;
use App\Articles\Resources\ArticleResource;

final class StoreArticleAction
{
    public function execute(StoreArticleRequest $request): ArticleResource
    {
        $article = new Article;
        $article->title = $request->input('article.title');
        $article->slug = self::uniqueSlug($article->title);
        $article->description = $request->input('article.description');
        $article->body = $request->input('article.body');
        $article->user_id = auth()->id();

        $article->save();

        if ($request->has('article.tagList')) {
            $tagRows = collect((array) $request->article['tagList'])->map(fn (string $tag): array => [
                'title' => $tag,
                'article_id' => $article->id,
            ])->all();

            Tag::query()->insert($tagRows);
        }

        $article->load(['author', 'tags', 'favorites']);

        return new ArticleResource($article);
    }

    /** The title's slug, or with `-2`, `-3`... when another article has it. */
    public static function uniqueSlug(string $title, ?int $except = null): string
    {
        $base = str()->slug($title);
        $slug = $base;
        for ($n = 2; Article::query()->where('slug', $slug)->when($except, fn ($q) => $q->where('id', '!=', $except))->exists(); $n++) {
            $slug = "{$base}-{$n}";
        }

        return $slug;
    }
}
