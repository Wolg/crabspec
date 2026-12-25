<?php

declare(strict_types=1);

namespace App\Articles\Actions\Articles;

use App\Articles\Models\Article;
use App\Articles\Models\Tag;
use App\Articles\Requests\UpdateArticleRequest;
use App\Articles\Resources\ArticleResource;
use Illuminate\Support\Facades\Gate;

final class UpdateArticleAction
{
    public function execute(Article $article, UpdateArticleRequest $request): ArticleResource
    {
        Gate::authorize('update', $article);

        if ($request->filled('article.title') && $request->input('article.title') !== $article->title) {
            $article->title = $request->input('article.title');
            $article->slug = StoreArticleAction::uniqueSlug($article->title, $article->id);
        }

        if ($request->filled('article.description')) {
            $article->description = $request->input('article.description');
        }

        if ($request->filled('article.body')) {
            $article->body = $request->input('article.body');
        }

        // Timestamps have whole seconds: an update always moves `updatedAt` forward.
        $article->updated_at = max(now()->startOfSecond(), $article->updated_at->copy()->addSecond());
        $article->save();

        if ($request->has('article.tagList')) {
            $article->tags()->delete();

            $tagRows = collect((array) $request->article['tagList'])->map(fn (string $tag): array => [
                'title' => $tag,
                'article_id' => $article->id,
            ])->all();

            Tag::query()->insert($tagRows);
        }

        $article->load(['author', 'tags', 'favorites']);

        return new ArticleResource($article);
    }
}
